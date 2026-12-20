//! `std::ctype_base`, `std::ctype<char>`, `std::num_put<char>`, and `std::num_get<char>`
//! (`??0?$ctype@D@std@@QEAA@PEBF_N_K@Z.yaml`, `??0?$num_put@DV...@Z.yaml`,
//! `??0?$num_get@DV...@Z.yaml`).

use crate::exceptions::{StdString, free, malloc};
use crate::locale::{
    Ctypevec, Facet, FacetVtable, ID_CTYPE_CHAR, ID_NUM_GET_CHAR, ID_NUM_PUT_CHAR, ID_NUMPUNCT_CHAR, Locale, Locinfo,
    facet_decref, facet_incref, locinfo_getctype, lookup_facet,
};
use crate::streambuf::{self, BasicStreambuf};
use crate::streams::IosBase;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicI32, Ordering};
use poly_msvcp::ctype;
use poly_msvcp::ios;
use poly_msvcp::numfmt::{self, CharSource, Punct};

// ----- std::ctype_base (16 bytes) ----------------------------------------------------------

unsafe extern "C" fn ctype_base_deleting_dtor(this: *mut Facet, flags: u32) -> *mut Facet {
    if flags & 1 != 0 {
        // SAFETY: object allocated via `operator new` (`malloc`).
        unsafe { free(this.cast()) };
    }
    this
}

#[unsafe(export_name = "??_7ctype_base@std@@6B@")]
pub static CTYPE_BASE_VTABLE: FacetVtable =
    FacetVtable { dtor: ctype_base_deleting_dtor, incref: facet_incref, decref: facet_decref };

#[unsafe(export_name = "??0ctype_base@std@@QEAA@_K@Z")]
pub unsafe extern "C" fn ctype_base_ctor(this: *mut Facet, refs: usize) -> *mut Facet {
    // SAFETY: caller's 16-byte `ctype_base` storage.
    unsafe {
        (*this).vptr = &CTYPE_BASE_VTABLE;
        (*this).refs = AtomicI32::new(refs as i32);
    }
    this
}

#[unsafe(export_name = "??_Fctype_base@std@@QEAAXXZ")]
pub unsafe extern "C" fn ctype_base_default_ctor(this: *mut Facet) {
    // SAFETY: caller's `ctype_base` storage.
    unsafe { ctype_base_ctor(this, 0) };
}

#[unsafe(export_name = "??1ctype_base@std@@UEAA@XZ")]
pub extern "C" fn ctype_base_dtor(_this: *mut Facet) {}

// ----- std::ctype<char> (48 bytes) ---------------------------------------------------------

/// 11-slot vtable of `std::ctype<char>` (`??0?$ctype@D@std@@QEAA@PEBF_N_K@Z.yaml`):
/// Overloaded virtual functions appear in REVERSE declaration order!
#[repr(C)]
pub struct CtypeCharVtable {
    pub dtor: unsafe extern "C" fn(*mut CtypeChar, u32) -> *mut CtypeChar,
    pub incref: unsafe extern "C" fn(*mut Facet),
    pub decref: unsafe extern "C" fn(*mut Facet) -> *mut Facet,
    pub do_tolower_range: unsafe extern "C" fn(*const CtypeChar, *mut u8, *const u8) -> *const u8,
    pub do_tolower_char: unsafe extern "C" fn(*const CtypeChar, u8) -> u8,
    pub do_toupper_range: unsafe extern "C" fn(*const CtypeChar, *mut u8, *const u8) -> *const u8,
    pub do_toupper_char: unsafe extern "C" fn(*const CtypeChar, u8) -> u8,
    pub do_widen_range: unsafe extern "C" fn(*const CtypeChar, *const u8, *const u8, *mut u8) -> *const u8,
    pub do_widen_char: unsafe extern "C" fn(*const CtypeChar, u8) -> u8,
    pub do_narrow_range: unsafe extern "C" fn(*const CtypeChar, *const u8, *const u8, u8, *mut u8) -> *const u8,
    pub do_narrow_char: unsafe extern "C" fn(*const CtypeChar, u8, u8) -> u8,
}

// SAFETY: read-only function pointer table.
unsafe impl Sync for CtypeCharVtable {}

/// `std::ctype<char>` (48 bytes: 0 vptr, 8 `_Myrefs`, 16 `_Ctypevec`).
#[repr(C)]
pub struct CtypeChar {
    pub vptr: *const CtypeCharVtable,
    pub refs: AtomicI32,
    pub ctype: Ctypevec,
}

const _: () = assert!(core::mem::size_of::<CtypeChar>() == ios::sizes::CTYPE_CHAR);
const _: () = assert!(core::mem::offset_of!(CtypeChar, refs) == 8);
const _: () = assert!(core::mem::offset_of!(CtypeChar, ctype) == 16);

// SAFETY: static classic instance is read-only.
unsafe impl Sync for CtypeChar {}

static CLASSIC_CTYPE: CtypeChar = CtypeChar {
    vptr: &CTYPE_CHAR_VTABLE,
    refs: AtomicI32::new(1),
    ctype: Ctypevec {
        page: 0,
        _pad: 0,
        table: ctype::CLASSIC_TABLE.as_ptr(),
        delfl: 0,
        _pad2: 0,
        locale_name: core::ptr::null_mut(),
    },
};

/// Resolve the `ctype<char>` facet for `loc`, falling back to `CLASSIC_CTYPE`.
pub(crate) unsafe fn resolve_ctype(loc: *const Locale) -> *const CtypeChar {
    let id = ID_CTYPE_CHAR.0.load(Ordering::Acquire);
    // SAFETY: valid `Locale`.
    let f = unsafe { lookup_facet(loc, id) };
    if !f.is_null() { f.cast() } else { &CLASSIC_CTYPE }
}

unsafe extern "C" fn ctype_char_deleting_dtor(this: *mut CtypeChar, flags: u32) -> *mut CtypeChar {
    // SAFETY: valid `CtypeChar`.
    unsafe {
        ctype_char_dtor(this);
        if flags & 1 != 0 {
            free(this.cast());
        }
    }
    this
}

#[unsafe(export_name = "?do_tolower@?$ctype@D@std@@MEBADD@Z")]
pub extern "C" fn ctype_do_tolower_char(_this: *const CtypeChar, ch: u8) -> u8 {
    ctype::tolower_char(ch)
}

#[unsafe(export_name = "?do_tolower@?$ctype@D@std@@MEBAPEBDPEADPEBD@Z")]
pub unsafe extern "C" fn ctype_do_tolower_range(_this: *const CtypeChar, first: *mut u8, last: *const u8) -> *const u8 {
    if !first.is_null() && !last.is_null() && (first as usize) < (last as usize) {
        let len = (last as usize) - (first as usize);
        // SAFETY: caller's mutable range `[first, last)`.
        let slice = unsafe { core::slice::from_raw_parts_mut(first, len) };
        ctype::tolower_slice(slice);
    }
    last
}

#[unsafe(export_name = "?do_toupper@?$ctype@D@std@@MEBADD@Z")]
pub extern "C" fn ctype_do_toupper_char(_this: *const CtypeChar, ch: u8) -> u8 {
    ctype::toupper_char(ch)
}

#[unsafe(export_name = "?do_toupper@?$ctype@D@std@@MEBAPEBDPEADPEBD@Z")]
pub unsafe extern "C" fn ctype_do_toupper_range(_this: *const CtypeChar, first: *mut u8, last: *const u8) -> *const u8 {
    if !first.is_null() && !last.is_null() && (first as usize) < (last as usize) {
        let len = (last as usize) - (first as usize);
        // SAFETY: caller's mutable range `[first, last)`.
        let slice = unsafe { core::slice::from_raw_parts_mut(first, len) };
        ctype::toupper_slice(slice);
    }
    last
}

#[unsafe(export_name = "?do_widen@?$ctype@D@std@@MEBADD@Z")]
pub extern "C" fn ctype_do_widen_char(_this: *const CtypeChar, ch: u8) -> u8 {
    ch
}

#[unsafe(export_name = "?do_widen@?$ctype@D@std@@MEBAPEBDPEBD0PEAD@Z")]
pub unsafe extern "C" fn ctype_do_widen_range(
    _this: *const CtypeChar,
    first: *const u8,
    last: *const u8,
    dest: *mut u8,
) -> *const u8 {
    if !first.is_null() && !last.is_null() && !dest.is_null() && (first as usize) < (last as usize) {
        let len = (last as usize) - (first as usize);
        // SAFETY: caller's input and destination buffers of length `len`.
        unsafe { core::ptr::copy(first, dest, len) };
    }
    last
}

#[unsafe(export_name = "?do_narrow@?$ctype@D@std@@MEBADDD@Z")]
pub extern "C" fn ctype_do_narrow_char(_this: *const CtypeChar, ch: u8, _dflt: u8) -> u8 {
    ch
}

#[unsafe(export_name = "?do_narrow@?$ctype@D@std@@MEBAPEBDPEBD0DPEAD@Z")]
pub unsafe extern "C" fn ctype_do_narrow_range(
    _this: *const CtypeChar,
    first: *const u8,
    last: *const u8,
    _dflt: u8,
    dest: *mut u8,
) -> *const u8 {
    if !first.is_null() && !last.is_null() && !dest.is_null() && (first as usize) < (last as usize) {
        let len = (last as usize) - (first as usize);
        // SAFETY: caller's input and destination buffers of length `len`.
        unsafe { core::ptr::copy(first, dest, len) };
    }
    last
}

#[unsafe(export_name = "??_7?$ctype@D@std@@6B@")]
pub static CTYPE_CHAR_VTABLE: CtypeCharVtable = CtypeCharVtable {
    dtor: ctype_char_deleting_dtor,
    incref: facet_incref,
    decref: facet_decref,
    do_tolower_range: ctype_do_tolower_range,
    do_tolower_char: ctype_do_tolower_char,
    do_toupper_range: ctype_do_toupper_range,
    do_toupper_char: ctype_do_toupper_char,
    do_widen_range: ctype_do_widen_range,
    do_widen_char: ctype_do_widen_char,
    do_narrow_range: ctype_do_narrow_range,
    do_narrow_char: ctype_do_narrow_char,
};

#[unsafe(export_name = "?table_size@?$ctype@D@std@@2_KB")]
pub static CTYPE_TABLE_SIZE: usize = ctype::TABLE_SIZE;

#[unsafe(export_name = "?classic_table@?$ctype@D@std@@SAPEBFXZ")]
pub extern "C" fn ctype_classic_table() -> *const i16 {
    ctype::CLASSIC_TABLE.as_ptr()
}

#[unsafe(export_name = "??0?$ctype@D@std@@QEAA@PEBF_N_K@Z")]
pub unsafe extern "C" fn ctype_ctor_table(
    this: *mut CtypeChar,
    tab: *const i16,
    del: bool,
    refs: usize,
) -> *mut CtypeChar {
    let table = if tab.is_null() { ctype::CLASSIC_TABLE.as_ptr() } else { tab };
    let delfl = if del && !tab.is_null() { -1 } else { 0 };
    // SAFETY: caller's 48-byte `CtypeChar` storage.
    unsafe {
        this.write(CtypeChar {
            vptr: &CTYPE_CHAR_VTABLE,
            refs: AtomicI32::new(refs as i32),
            ctype: Ctypevec { page: 0, _pad: 0, table, delfl, _pad2: 0, locale_name: core::ptr::null_mut() },
        });
    }
    this
}

#[unsafe(export_name = "??0?$ctype@D@std@@QEAA@AEBV_Locinfo@1@_K@Z")]
pub unsafe extern "C" fn ctype_ctor_locinfo(this: *mut CtypeChar, li: *const Locinfo, refs: usize) -> *mut CtypeChar {
    // SAFETY: caller's 48-byte `CtypeChar` storage and valid `Locinfo`.
    unsafe {
        (*this).vptr = &CTYPE_CHAR_VTABLE;
        (*this).refs = AtomicI32::new(refs as i32);
        ctype_init(this, li);
    }
    this
}

#[unsafe(export_name = "??_F?$ctype@D@std@@QEAAXXZ")]
pub unsafe extern "C" fn ctype_default_ctor(this: *mut CtypeChar) {
    // SAFETY: default arguments `(nullptr, false, 0)`.
    unsafe { ctype_ctor_table(this, core::ptr::null(), false, 0) };
}

#[unsafe(export_name = "?_Init@?$ctype@D@std@@IEAAXAEBV_Locinfo@2@@Z")]
pub unsafe extern "C" fn ctype_init(this: *mut CtypeChar, li: *const Locinfo) {
    // SAFETY: writes `_Ctypevec` into `(*this).ctype`.
    unsafe { locinfo_getctype(li, &raw mut (*this).ctype) };
}

#[unsafe(export_name = "?_Tidy@?$ctype@D@std@@IEAAXXZ")]
pub unsafe extern "C" fn ctype_tidy(this: *mut CtypeChar) {
    // SAFETY: valid `CtypeChar`.
    unsafe {
        let c = &mut (*this).ctype;
        if c.delfl != 0 && !c.table.is_null() && !core::ptr::eq(c.table, ctype::CLASSIC_TABLE.as_ptr()) {
            free(c.table.cast_mut().cast());
        }
        c.table = core::ptr::null();
        c.delfl = 0;
        if !c.locale_name.is_null() {
            free(c.locale_name);
            c.locale_name = core::ptr::null_mut();
        }
    }
}

#[unsafe(export_name = "??1?$ctype@D@std@@MEAA@XZ")]
pub unsafe extern "C" fn ctype_char_dtor(this: *mut CtypeChar) {
    // SAFETY: valid `CtypeChar`.
    unsafe { ctype_tidy(this) };
}

#[unsafe(export_name = "?_Getcat@?$ctype@D@std@@SA_KPEAPEBVfacet@locale@2@PEBV42@@Z")]
pub unsafe extern "C" fn ctype_getcat(pf: *mut *const Facet, _loc: *const Locale) -> usize {
    // SAFETY: `pf` is non-null, so reading `*pf` checks whether the caller wants a new facet.
    if !pf.is_null() && unsafe { (*pf).is_null() } {
        // SAFETY: allocate `CtypeChar` with heap copy of classic table (`delfl = 1`).
        let mem = unsafe { malloc(core::mem::size_of::<CtypeChar>()) }.cast::<CtypeChar>();
        if !mem.is_null() {
            // SAFETY: initialise via `locinfo_getctype` with `refs = 0`.
            unsafe {
                (*mem).vptr = &CTYPE_CHAR_VTABLE;
                (*mem).refs = AtomicI32::new(0);
                locinfo_getctype(core::ptr::null(), &raw mut (*mem).ctype);
                *pf = mem.cast();
            }
        }
    }
    ios::LOCALE_CAT_CTYPE as usize
}

#[unsafe(export_name = "?table@?$ctype@D@std@@QEBAPEBFXZ")]
pub unsafe extern "C" fn ctype_table(this: *const CtypeChar) -> *const i16 {
    // SAFETY: valid `CtypeChar`.
    unsafe { (*this).ctype.table }
}

unsafe fn table_ref<'a>(this: *const CtypeChar) -> &'a [i16; ctype::TABLE_SIZE] {
    // SAFETY: valid `CtypeChar` with a 256-entry table (or fallback to `CLASSIC_TABLE`).
    let p = unsafe { (*this).ctype.table };
    if p.is_null() { &ctype::CLASSIC_TABLE } else { unsafe { &*p.cast::<[i16; ctype::TABLE_SIZE]>() } }
}

#[unsafe(export_name = "?is@?$ctype@D@std@@QEBA_NFD@Z")]
pub unsafe extern "C" fn ctype_is_char(this: *const CtypeChar, mask: i16, ch: u8) -> bool {
    // SAFETY: valid `CtypeChar`.
    ctype::is_char(unsafe { table_ref(this) }, mask, ch)
}

#[unsafe(export_name = "?is@?$ctype@D@std@@QEBAPEBDPEBD0PEAF@Z")]
pub unsafe extern "C" fn ctype_is_range(
    this: *const CtypeChar,
    first: *const u8,
    last: *const u8,
    dest: *mut i16,
) -> *const u8 {
    if !first.is_null() && !last.is_null() && !dest.is_null() && (first as usize) < (last as usize) {
        let len = (last as usize) - (first as usize);
        // SAFETY: caller's input and dest arrays of length `len`.
        let (inp, out) =
            unsafe { (core::slice::from_raw_parts(first, len), core::slice::from_raw_parts_mut(dest, len)) };
        ctype::is_range(unsafe { table_ref(this) }, inp, out);
    }
    last
}

#[unsafe(export_name = "?scan_is@?$ctype@D@std@@QEBAPEBDFPEBD0@Z")]
pub unsafe extern "C" fn ctype_scan_is(
    this: *const CtypeChar,
    mask: i16,
    first: *const u8,
    last: *const u8,
) -> *const u8 {
    if first.is_null() || last.is_null() || (first as usize) >= (last as usize) {
        return last;
    }
    let len = (last as usize) - (first as usize);
    // SAFETY: caller's byte slice `[first, last)`.
    let inp = unsafe { core::slice::from_raw_parts(first, len) };
    let off = ctype::scan_is(unsafe { table_ref(this) }, mask, inp);
    // SAFETY: `off <= len`.
    unsafe { first.add(off) }
}

#[unsafe(export_name = "?scan_not@?$ctype@D@std@@QEBAPEBDFPEBD0@Z")]
pub unsafe extern "C" fn ctype_scan_not(
    this: *const CtypeChar,
    mask: i16,
    first: *const u8,
    last: *const u8,
) -> *const u8 {
    if first.is_null() || last.is_null() || (first as usize) >= (last as usize) {
        return last;
    }
    let len = (last as usize) - (first as usize);
    // SAFETY: caller's byte slice `[first, last)`.
    let inp = unsafe { core::slice::from_raw_parts(first, len) };
    let off = ctype::scan_not(unsafe { table_ref(this) }, mask, inp);
    // SAFETY: `off <= len`.
    unsafe { first.add(off) }
}

#[unsafe(export_name = "?tolower@?$ctype@D@std@@QEBADD@Z")]
pub unsafe extern "C" fn ctype_tolower_char(this: *const CtypeChar, ch: u8) -> u8 {
    // SAFETY: virtual dispatch to slot 4 (`do_tolower(char)`).
    unsafe { ((*(*this).vptr).do_tolower_char)(this, ch) }
}

#[unsafe(export_name = "?tolower@?$ctype@D@std@@QEBAPEBDPEADPEBD@Z")]
pub unsafe extern "C" fn ctype_tolower_range(this: *const CtypeChar, first: *mut u8, last: *const u8) -> *const u8 {
    // SAFETY: virtual dispatch to slot 3 (`do_tolower(char*, const char*)`).
    unsafe { ((*(*this).vptr).do_tolower_range)(this, first, last) }
}

#[unsafe(export_name = "?toupper@?$ctype@D@std@@QEBADD@Z")]
pub unsafe extern "C" fn ctype_toupper_char(this: *const CtypeChar, ch: u8) -> u8 {
    // SAFETY: virtual dispatch to slot 6 (`do_toupper(char)`).
    unsafe { ((*(*this).vptr).do_toupper_char)(this, ch) }
}

#[unsafe(export_name = "?toupper@?$ctype@D@std@@QEBAPEBDPEADPEBD@Z")]
pub unsafe extern "C" fn ctype_toupper_range(this: *const CtypeChar, first: *mut u8, last: *const u8) -> *const u8 {
    // SAFETY: virtual dispatch to slot 5 (`do_toupper(char*, const char*)`).
    unsafe { ((*(*this).vptr).do_toupper_range)(this, first, last) }
}

#[unsafe(export_name = "?widen@?$ctype@D@std@@QEBADD@Z")]
pub unsafe extern "C" fn ctype_widen_char(this: *const CtypeChar, ch: u8) -> u8 {
    // SAFETY: virtual dispatch to slot 8 (`do_widen(char)`).
    unsafe { ((*(*this).vptr).do_widen_char)(this, ch) }
}

#[unsafe(export_name = "?widen@?$ctype@D@std@@QEBAPEBDPEBD0PEAD@Z")]
pub unsafe extern "C" fn ctype_widen_range(
    this: *const CtypeChar,
    first: *const u8,
    last: *const u8,
    dest: *mut u8,
) -> *const u8 {
    // SAFETY: virtual dispatch to slot 7 (`do_widen(const char*, const char*, char*)`).
    unsafe { ((*(*this).vptr).do_widen_range)(this, first, last, dest) }
}

#[unsafe(export_name = "?narrow@?$ctype@D@std@@QEBADDD@Z")]
pub unsafe extern "C" fn ctype_narrow_char(this: *const CtypeChar, ch: u8, dflt: u8) -> u8 {
    // SAFETY: virtual dispatch to slot 10 (`do_narrow(char, char)`).
    unsafe { ((*(*this).vptr).do_narrow_char)(this, ch, dflt) }
}

#[unsafe(export_name = "?narrow@?$ctype@D@std@@QEBAPEBDPEBD0DPEAD@Z")]
pub unsafe extern "C" fn ctype_narrow_range(
    this: *const CtypeChar,
    first: *const u8,
    last: *const u8,
    dflt: u8,
    dest: *mut u8,
) -> *const u8 {
    // SAFETY: virtual dispatch to slot 9 (`do_narrow(const char*, const char*, char, char*)`).
    unsafe { ((*(*this).vptr).do_narrow_range)(this, first, last, dflt, dest) }
}

// ----- reading std::numpunct<char> from a stream's locale ----------------------------------

/// Virtual table of a program's `std::numpunct<char>` (`??0?$num_put@...yaml`).
#[repr(C)]
struct NumpunctVtable {
    dtor: unsafe extern "C" fn(*mut Facet, u32) -> *mut Facet,
    incref: unsafe extern "C" fn(*mut Facet),
    decref: unsafe extern "C" fn(*mut Facet) -> *mut Facet,
    do_decimal_point: unsafe extern "C" fn(*const Facet) -> u8,
    do_thousands_sep: unsafe extern "C" fn(*const Facet) -> u8,
    do_grouping: unsafe extern "C" fn(*const Facet, *mut StdString) -> *mut StdString,
    do_falsename: unsafe extern "C" fn(*const Facet, *mut StdString) -> *mut StdString,
    do_truename: unsafe extern "C" fn(*const Facet, *mut StdString) -> *mut StdString,
}

/// Owned punctuation data read from a stream's `numpunct<char>` facet.
struct OwnedPunct {
    decimal_point: u8,
    thousands_sep: u8,
    grouping: Vec<u8>,
    truename: Vec<u8>,
    falsename: Vec<u8>,
}

impl OwnedPunct {
    fn classic() -> Self {
        Self {
            decimal_point: b'.',
            thousands_sep: b',',
            grouping: Vec::new(),
            truename: b"true".to_vec(),
            falsename: b"false".to_vec(),
        }
    }

    fn as_punct(&self) -> Punct<'_> {
        Punct {
            decimal_point: self.decimal_point,
            thousands_sep: self.thousands_sep,
            grouping: &self.grouping,
            truename: &self.truename,
            falsename: &self.falsename,
        }
    }
}

unsafe fn read_numpunct(ios: *const IosBase) -> OwnedPunct {
    let id = ID_NUMPUNCT_CHAR.0.load(Ordering::Acquire);
    if id == 0 || ios.is_null() {
        return OwnedPunct::classic();
    }
    // SAFETY: valid `IosBase` with optional `_Ploc`.
    let loc = unsafe { (*ios).ploc };
    // SAFETY: look up `numpunct<char>` in the stream's locale.
    let f = unsafe { lookup_facet(loc, id) };
    if f.is_null() {
        return OwnedPunct::classic();
    }
    // SAFETY: `f` is a `std::numpunct<char>` (or user subclass) with `NumpunctVtable`.
    unsafe {
        let vt = (*f).vptr.cast::<NumpunctVtable>();
        let dp = ((*vt).do_decimal_point)(f);
        let ts = ((*vt).do_thousands_sep)(f);

        let mut s_grp = StdString { buf: [0; 16], size: 0, cap: 15 };
        ((*vt).do_grouping)(f, &raw mut s_grp);
        let grouping = s_grp.as_bytes().to_vec();
        s_grp.drop_in_place();

        let mut s_false = StdString { buf: [0; 16], size: 0, cap: 15 };
        ((*vt).do_falsename)(f, &raw mut s_false);
        let falsename = s_false.as_bytes().to_vec();
        s_false.drop_in_place();

        let mut s_true = StdString { buf: [0; 16], size: 0, cap: 15 };
        ((*vt).do_truename)(f, &raw mut s_true);
        let truename = s_true.as_bytes().to_vec();
        s_true.drop_in_place();

        OwnedPunct { decimal_point: dp, thousands_sep: ts, grouping, truename, falsename }
    }
}

// ----- std::ostreambuf_iterator<char> & std::istreambuf_iterator<char> (16 bytes each) -----

/// `std::ostreambuf_iterator<char>` (16 bytes: `bool _Failed` at 0, `streambuf* _Strbuf` at 8).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct OstreambufIterator {
    pub failed: bool,
    pub strbuf: *mut BasicStreambuf,
}

const _: () = assert!(core::mem::size_of::<OstreambufIterator>() == ios::sizes::OSTREAMBUF_ITERATOR);
const _: () = assert!(core::mem::offset_of!(OstreambufIterator, strbuf) == 8);

impl OstreambufIterator {
    pub fn write_bytes(&mut self, bytes: &[u8]) {
        if self.failed || self.strbuf.is_null() {
            self.failed = true;
            return;
        }
        for &b in bytes {
            // SAFETY: valid `BasicStreambuf`.
            let r = unsafe { streambuf::streambuf_sputc(self.strbuf, b) };
            if r == -1 {
                self.failed = true;
                return;
            }
        }
    }
}

/// `std::istreambuf_iterator<char>` (16 bytes: `streambuf* _Strbuf` at 0, `bool _Got` at 8,
/// `char _Val` at 9).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct IstreambufIterator {
    pub strbuf: *mut BasicStreambuf,
    pub got: bool,
    pub val: u8,
}

const _: () = assert!(core::mem::size_of::<IstreambufIterator>() == ios::sizes::ISTREAMBUF_ITERATOR);
const _: () = assert!(core::mem::offset_of!(IstreambufIterator, strbuf) == 0);

struct IterSource {
    it: IstreambufIterator,
}

impl IterSource {
    fn new(it: IstreambufIterator) -> Self {
        Self { it }
    }

    fn into_iter(self) -> IstreambufIterator {
        self.it
    }
}

impl CharSource for IterSource {
    fn peek(&mut self) -> Option<u8> {
        if self.it.strbuf.is_null() {
            return None;
        }
        if self.it.got {
            return Some(self.it.val);
        }
        // SAFETY: valid `BasicStreambuf`.
        let c = unsafe { streambuf::streambuf_sgetc(self.it.strbuf) };
        if c == -1 {
            self.it.strbuf = core::ptr::null_mut();
            self.it.got = true;
            None
        } else {
            self.it.val = c as u8;
            self.it.got = true;
            Some(c as u8)
        }
    }

    fn bump(&mut self) {
        if self.it.strbuf.is_null() {
            return;
        }
        // SAFETY: valid `BasicStreambuf`.
        let c = unsafe { streambuf::streambuf_sbumpc(self.it.strbuf) };
        if c == -1 {
            self.it.strbuf = core::ptr::null_mut();
            self.it.got = true;
        } else {
            self.it.got = false;
        }
    }
}

// ----- std::num_put<char, ostreambuf_iterator<char>> (16 bytes) ----------------------------

/// 11-slot vtable of `std::num_put<char>` (`??0?$num_put@DV...@Z.yaml`):
/// 0 dtor, 1 _Incref, 2 _Decref, then 8 `do_put` overloads in REVERSE declaration order!
#[repr(C)]
pub struct NumPutVtable {
    pub dtor: unsafe extern "C" fn(*mut NumPut, u32) -> *mut NumPut,
    pub incref: unsafe extern "C" fn(*mut Facet),
    pub decref: unsafe extern "C" fn(*mut Facet) -> *mut Facet,
    pub do_put_ptr: unsafe extern "C" fn(
        *const NumPut,
        *mut OstreambufIterator,
        *const OstreambufIterator,
        *mut IosBase,
        u8,
        *const u8,
    ) -> *mut OstreambufIterator,
    pub do_put_ldouble: unsafe extern "C" fn(
        *const NumPut,
        *mut OstreambufIterator,
        *const OstreambufIterator,
        *mut IosBase,
        u8,
        f64,
    ) -> *mut OstreambufIterator,
    pub do_put_double: unsafe extern "C" fn(
        *const NumPut,
        *mut OstreambufIterator,
        *const OstreambufIterator,
        *mut IosBase,
        u8,
        f64,
    ) -> *mut OstreambufIterator,
    pub do_put_ullong: unsafe extern "C" fn(
        *const NumPut,
        *mut OstreambufIterator,
        *const OstreambufIterator,
        *mut IosBase,
        u8,
        u64,
    ) -> *mut OstreambufIterator,
    pub do_put_llong: unsafe extern "C" fn(
        *const NumPut,
        *mut OstreambufIterator,
        *const OstreambufIterator,
        *mut IosBase,
        u8,
        i64,
    ) -> *mut OstreambufIterator,
    pub do_put_ulong: unsafe extern "C" fn(
        *const NumPut,
        *mut OstreambufIterator,
        *const OstreambufIterator,
        *mut IosBase,
        u8,
        u32,
    ) -> *mut OstreambufIterator,
    pub do_put_long: unsafe extern "C" fn(
        *const NumPut,
        *mut OstreambufIterator,
        *const OstreambufIterator,
        *mut IosBase,
        u8,
        i32,
    ) -> *mut OstreambufIterator,
    pub do_put_bool: unsafe extern "C" fn(
        *const NumPut,
        *mut OstreambufIterator,
        *const OstreambufIterator,
        *mut IosBase,
        u8,
        bool,
    ) -> *mut OstreambufIterator,
}

// SAFETY: read-only vtable.
unsafe impl Sync for NumPutVtable {}

/// `std::num_put<char, ostreambuf_iterator<char>>` (16 bytes).
#[repr(C)]
pub struct NumPut {
    pub vptr: *const NumPutVtable,
    pub refs: AtomicI32,
}

const _: () = assert!(core::mem::size_of::<NumPut>() == ios::sizes::NUM_PUT);

// SAFETY: static classic instance is read-only.
unsafe impl Sync for NumPut {}

static CLASSIC_NUM_PUT: NumPut = NumPut { vptr: &NUM_PUT_VTABLE, refs: AtomicI32::new(1) };

/// Resolve `num_put<char>` from `loc`, falling back to `CLASSIC_NUM_PUT`.
pub(crate) unsafe fn resolve_num_put(loc: *const Locale) -> *const NumPut {
    let id = ID_NUM_PUT_CHAR.0.load(Ordering::Acquire);
    // SAFETY: valid `Locale`.
    let f = unsafe { lookup_facet(loc, id) };
    if !f.is_null() { f.cast() } else { &CLASSIC_NUM_PUT }
}

unsafe extern "C" fn num_put_deleting_dtor(this: *mut NumPut, flags: u32) -> *mut NumPut {
    if flags & 1 != 0 {
        // SAFETY: object allocated via `operator new` (`malloc`).
        unsafe { free(this.cast()) };
    }
    this
}

unsafe fn finish_put(
    out: *mut OstreambufIterator,
    it: *const OstreambufIterator,
    ios: *mut IosBase,
    bytes: &[u8],
) -> *mut OstreambufIterator {
    // SAFETY: valid `it`, `ios`, `out`.
    unsafe {
        let mut iter = *it;
        iter.write_bytes(bytes);
        if !ios.is_null() {
            (*ios).wide = 0;
        }
        out.write(iter);
    }
    out
}

#[unsafe(export_name = "?do_put@?$num_put@DV?$ostreambuf_iterator@DU?$char_traits@D@std@@@std@@@std@@MEBA?AV?$ostreambuf_iterator@DU?$char_traits@D@std@@@2@V32@AEAVios_base@2@D_N@Z")]
pub unsafe extern "C" fn num_put_do_put_bool(
    _this: *const NumPut,
    out: *mut OstreambufIterator,
    it: *const OstreambufIterator,
    ios: *mut IosBase,
    fill: u8,
    val: bool,
) -> *mut OstreambufIterator {
    // SAFETY: valid `ios` and `it`.
    unsafe {
        let punct = read_numpunct(ios);
        let bytes = numfmt::format_bool(val, (*ios).fmtfl, (*ios).wide, fill, &punct.as_punct());
        finish_put(out, it, ios, &bytes)
    }
}

#[unsafe(export_name = "?do_put@?$num_put@DV?$ostreambuf_iterator@DU?$char_traits@D@std@@@std@@@std@@MEBA?AV?$ostreambuf_iterator@DU?$char_traits@D@std@@@2@V32@AEAVios_base@2@DJ@Z")]
pub unsafe extern "C" fn num_put_do_put_long(
    _this: *const NumPut,
    out: *mut OstreambufIterator,
    it: *const OstreambufIterator,
    ios: *mut IosBase,
    fill: u8,
    val: i32,
) -> *mut OstreambufIterator {
    // SAFETY: valid `ios` and `it`.
    unsafe {
        let punct = read_numpunct(ios);
        let bytes = numfmt::format_signed(i64::from(val), 32, (*ios).fmtfl, (*ios).wide, fill, &punct.as_punct());
        finish_put(out, it, ios, &bytes)
    }
}

#[unsafe(export_name = "?do_put@?$num_put@DV?$ostreambuf_iterator@DU?$char_traits@D@std@@@std@@@std@@MEBA?AV?$ostreambuf_iterator@DU?$char_traits@D@std@@@2@V32@AEAVios_base@2@DK@Z")]
pub unsafe extern "C" fn num_put_do_put_ulong(
    _this: *const NumPut,
    out: *mut OstreambufIterator,
    it: *const OstreambufIterator,
    ios: *mut IosBase,
    fill: u8,
    val: u32,
) -> *mut OstreambufIterator {
    // SAFETY: valid `ios` and `it`.
    unsafe {
        let punct = read_numpunct(ios);
        let bytes = numfmt::format_unsigned(u64::from(val), (*ios).fmtfl, (*ios).wide, fill, &punct.as_punct());
        finish_put(out, it, ios, &bytes)
    }
}

#[unsafe(export_name = "?do_put@?$num_put@DV?$ostreambuf_iterator@DU?$char_traits@D@std@@@std@@@std@@MEBA?AV?$ostreambuf_iterator@DU?$char_traits@D@std@@@2@V32@AEAVios_base@2@D_J@Z")]
pub unsafe extern "C" fn num_put_do_put_llong(
    _this: *const NumPut,
    out: *mut OstreambufIterator,
    it: *const OstreambufIterator,
    ios: *mut IosBase,
    fill: u8,
    val: i64,
) -> *mut OstreambufIterator {
    // SAFETY: valid `ios` and `it`.
    unsafe {
        let punct = read_numpunct(ios);
        let bytes = numfmt::format_signed(val, 64, (*ios).fmtfl, (*ios).wide, fill, &punct.as_punct());
        finish_put(out, it, ios, &bytes)
    }
}

#[unsafe(export_name = "?do_put@?$num_put@DV?$ostreambuf_iterator@DU?$char_traits@D@std@@@std@@@std@@MEBA?AV?$ostreambuf_iterator@DU?$char_traits@D@std@@@2@V32@AEAVios_base@2@D_K@Z")]
pub unsafe extern "C" fn num_put_do_put_ullong(
    _this: *const NumPut,
    out: *mut OstreambufIterator,
    it: *const OstreambufIterator,
    ios: *mut IosBase,
    fill: u8,
    val: u64,
) -> *mut OstreambufIterator {
    // SAFETY: valid `ios` and `it`.
    unsafe {
        let punct = read_numpunct(ios);
        let bytes = numfmt::format_unsigned(val, (*ios).fmtfl, (*ios).wide, fill, &punct.as_punct());
        finish_put(out, it, ios, &bytes)
    }
}

#[unsafe(export_name = "?do_put@?$num_put@DV?$ostreambuf_iterator@DU?$char_traits@D@std@@@std@@@std@@MEBA?AV?$ostreambuf_iterator@DU?$char_traits@D@std@@@2@V32@AEAVios_base@2@DN@Z")]
pub unsafe extern "C" fn num_put_do_put_double(
    _this: *const NumPut,
    out: *mut OstreambufIterator,
    it: *const OstreambufIterator,
    ios: *mut IosBase,
    fill: u8,
    val: f64,
) -> *mut OstreambufIterator {
    // SAFETY: valid `ios` and `it`.
    unsafe {
        let punct = read_numpunct(ios);
        let bytes = numfmt::format_float(val, (*ios).fmtfl, (*ios).prec, (*ios).wide, fill, &punct.as_punct());
        finish_put(out, it, ios, &bytes)
    }
}

#[unsafe(export_name = "?do_put@?$num_put@DV?$ostreambuf_iterator@DU?$char_traits@D@std@@@std@@@std@@MEBA?AV?$ostreambuf_iterator@DU?$char_traits@D@std@@@2@V32@AEAVios_base@2@DO@Z")]
pub unsafe extern "C" fn num_put_do_put_ldouble(
    this: *const NumPut,
    out: *mut OstreambufIterator,
    it: *const OstreambufIterator,
    ios: *mut IosBase,
    fill: u8,
    val: f64,
) -> *mut OstreambufIterator {
    // SAFETY: `long double` is `double` on Windows x64.
    unsafe { num_put_do_put_double(this, out, it, ios, fill, val) }
}

#[unsafe(export_name = "?do_put@?$num_put@DV?$ostreambuf_iterator@DU?$char_traits@D@std@@@std@@@std@@MEBA?AV?$ostreambuf_iterator@DU?$char_traits@D@std@@@2@V32@AEAVios_base@2@DPEBX@Z")]
pub unsafe extern "C" fn num_put_do_put_ptr(
    _this: *const NumPut,
    out: *mut OstreambufIterator,
    it: *const OstreambufIterator,
    ios: *mut IosBase,
    fill: u8,
    val: *const u8,
) -> *mut OstreambufIterator {
    // SAFETY: valid `ios` and `it`.
    unsafe {
        let punct = read_numpunct(ios);
        let bytes = numfmt::format_pointer(val as usize, (*ios).fmtfl, (*ios).wide, fill, &punct.as_punct());
        finish_put(out, it, ios, &bytes)
    }
}

#[unsafe(export_name = "??_7?$num_put@DV?$ostreambuf_iterator@DU?$char_traits@D@std@@@std@@@std@@6B@")]
pub static NUM_PUT_VTABLE: NumPutVtable = NumPutVtable {
    dtor: num_put_deleting_dtor,
    incref: facet_incref,
    decref: facet_decref,
    do_put_ptr: num_put_do_put_ptr,
    do_put_ldouble: num_put_do_put_ldouble,
    do_put_double: num_put_do_put_double,
    do_put_ullong: num_put_do_put_ullong,
    do_put_llong: num_put_do_put_llong,
    do_put_ulong: num_put_do_put_ulong,
    do_put_long: num_put_do_put_long,
    do_put_bool: num_put_do_put_bool,
};

macro_rules! num_put_wrappers {
    ($($export:literal $fn:ident $slot:ident $ty:ty;)*) => {$(
        #[unsafe(export_name = $export)]
        pub unsafe extern "C" fn $fn(
            this: *const NumPut,
            out: *mut OstreambufIterator,
            it: *const OstreambufIterator,
            ios: *mut IosBase,
            fill: u8,
            val: $ty,
        ) -> *mut OstreambufIterator {
            // SAFETY: virtual dispatch through `num_put` vtable.
            unsafe { ((*(*this).vptr).$slot)(this, out, it, ios, fill, val) }
        }
    )*};
}

num_put_wrappers! {
    "?put@?$num_put@DV?$ostreambuf_iterator@DU?$char_traits@D@std@@@std@@@std@@QEBA?AV?$ostreambuf_iterator@DU?$char_traits@D@std@@@2@V32@AEAVios_base@2@D_N@Z" num_put_put_bool do_put_bool bool;
    "?put@?$num_put@DV?$ostreambuf_iterator@DU?$char_traits@D@std@@@std@@@std@@QEBA?AV?$ostreambuf_iterator@DU?$char_traits@D@std@@@2@V32@AEAVios_base@2@DJ@Z" num_put_put_long do_put_long i32;
    "?put@?$num_put@DV?$ostreambuf_iterator@DU?$char_traits@D@std@@@std@@@std@@QEBA?AV?$ostreambuf_iterator@DU?$char_traits@D@std@@@2@V32@AEAVios_base@2@DK@Z" num_put_put_ulong do_put_ulong u32;
    "?put@?$num_put@DV?$ostreambuf_iterator@DU?$char_traits@D@std@@@std@@@std@@QEBA?AV?$ostreambuf_iterator@DU?$char_traits@D@std@@@2@V32@AEAVios_base@2@D_J@Z" num_put_put_llong do_put_llong i64;
    "?put@?$num_put@DV?$ostreambuf_iterator@DU?$char_traits@D@std@@@std@@@std@@QEBA?AV?$ostreambuf_iterator@DU?$char_traits@D@std@@@2@V32@AEAVios_base@2@D_K@Z" num_put_put_ullong do_put_ullong u64;
    "?put@?$num_put@DV?$ostreambuf_iterator@DU?$char_traits@D@std@@@std@@@std@@QEBA?AV?$ostreambuf_iterator@DU?$char_traits@D@std@@@2@V32@AEAVios_base@2@DN@Z" num_put_put_double do_put_double f64;
    "?put@?$num_put@DV?$ostreambuf_iterator@DU?$char_traits@D@std@@@std@@@std@@QEBA?AV?$ostreambuf_iterator@DU?$char_traits@D@std@@@2@V32@AEAVios_base@2@DO@Z" num_put_put_ldouble do_put_ldouble f64;
    "?put@?$num_put@DV?$ostreambuf_iterator@DU?$char_traits@D@std@@@std@@@std@@QEBA?AV?$ostreambuf_iterator@DU?$char_traits@D@std@@@2@V32@AEAVios_base@2@DPEBX@Z" num_put_put_ptr do_put_ptr *const u8;
}

#[unsafe(export_name = "??0?$num_put@DV?$ostreambuf_iterator@DU?$char_traits@D@std@@@std@@@std@@QEAA@_K@Z")]
pub unsafe extern "C" fn num_put_ctor(this: *mut NumPut, refs: usize) -> *mut NumPut {
    // SAFETY: caller's 16-byte `NumPut`.
    unsafe { this.write(NumPut { vptr: &NUM_PUT_VTABLE, refs: AtomicI32::new(refs as i32) }) };
    this
}

#[unsafe(export_name = "??0?$num_put@DV?$ostreambuf_iterator@DU?$char_traits@D@std@@@std@@@std@@QEAA@AEBV_Locinfo@1@_K@Z")]
pub unsafe extern "C" fn num_put_ctor_locinfo(this: *mut NumPut, _li: *const Locinfo, refs: usize) -> *mut NumPut {
    // SAFETY: caller's `NumPut`.
    unsafe { num_put_ctor(this, refs) }
}

#[unsafe(export_name = "??_F?$num_put@DV?$ostreambuf_iterator@DU?$char_traits@D@std@@@std@@@std@@QEAAXXZ")]
pub unsafe extern "C" fn num_put_default_ctor(this: *mut NumPut) {
    // SAFETY: caller's `NumPut`.
    unsafe { num_put_ctor(this, 0) };
}

#[unsafe(export_name = "??1?$num_put@DV?$ostreambuf_iterator@DU?$char_traits@D@std@@@std@@@std@@MEAA@XZ")]
pub extern "C" fn num_put_dtor(_this: *mut NumPut) {}

#[unsafe(export_name = "?_Init@?$num_put@DV?$ostreambuf_iterator@DU?$char_traits@D@std@@@std@@@std@@IEAAXAEBV_Locinfo@2@@Z")]
pub extern "C" fn num_put_init(_this: *mut NumPut, _li: *const Locinfo) {}

#[unsafe(export_name = "?_Getcat@?$num_put@DV?$ostreambuf_iterator@DU?$char_traits@D@std@@@std@@@std@@SA_KPEAPEBVfacet@locale@2@PEBV42@@Z")]
pub unsafe extern "C" fn num_put_getcat(pf: *mut *const Facet, _loc: *const Locale) -> usize {
    // SAFETY: `pf` is non-null, so reading `*pf` checks whether the caller wants a new facet.
    if !pf.is_null() && unsafe { (*pf).is_null() } {
        // SAFETY: allocate `NumPut` on CRT heap.
        let mem = unsafe { malloc(core::mem::size_of::<NumPut>()) }.cast::<NumPut>();
        if !mem.is_null() {
            // SAFETY: construct with `refs = 0`.
            unsafe {
                num_put_ctor(mem, 0);
                *pf = mem.cast();
            }
        }
    }
    ios::LOCALE_CAT_NUMERIC as usize
}

#[unsafe(export_name = "?_Put@?$num_put@DV?$ostreambuf_iterator@DU?$char_traits@D@std@@@std@@@std@@AEBA?AV?$ostreambuf_iterator@DU?$char_traits@D@std@@@2@V32@PEBD_K@Z")]
pub unsafe extern "C" fn num_put_priv_put(
    _this: *const NumPut,
    out: *mut OstreambufIterator,
    it: *const OstreambufIterator,
    buf: *const u8,
    count: usize,
) -> *mut OstreambufIterator {
    // SAFETY: valid `it`, `buf` of `count` bytes, `out`.
    unsafe {
        let mut iter = *it;
        if count > 0 && !buf.is_null() {
            iter.write_bytes(core::slice::from_raw_parts(buf, count));
        }
        out.write(iter);
    }
    out
}

#[unsafe(export_name = "?_Rep@?$num_put@DV?$ostreambuf_iterator@DU?$char_traits@D@std@@@std@@@std@@AEBA?AV?$ostreambuf_iterator@DU?$char_traits@D@std@@@2@V32@D_K@Z")]
pub unsafe extern "C" fn num_put_priv_rep(
    _this: *const NumPut,
    out: *mut OstreambufIterator,
    it: *const OstreambufIterator,
    ch: u8,
    count: usize,
) -> *mut OstreambufIterator {
    // SAFETY: valid `it` and `out`.
    unsafe {
        let mut iter = *it;
        for _ in 0..count {
            iter.write_bytes(&[ch]);
            if iter.failed {
                break;
            }
        }
        out.write(iter);
    }
    out
}

#[unsafe(export_name = "?_Iput@?$num_put@DV?$ostreambuf_iterator@DU?$char_traits@D@std@@@std@@@std@@AEBA?AV?$ostreambuf_iterator@DU?$char_traits@D@std@@@2@V32@AEAVios_base@2@DPEAD_K@Z")]
pub unsafe extern "C" fn num_put_priv_iput(
    _this: *const NumPut,
    out: *mut OstreambufIterator,
    it: *const OstreambufIterator,
    ios: *mut IosBase,
    fill: u8,
    buf: *mut u8,
    count: usize,
) -> *mut OstreambufIterator {
    // SAFETY: caller's buffer and iterator.
    unsafe {
        let slice = if count > 0 && !buf.is_null() { core::slice::from_raw_parts(buf, count) } else { &[] };
        let padded = numfmt::apply_padding(b"", slice, (*ios).fmtfl, (*ios).wide, fill);
        finish_put(out, it, ios, &padded)
    }
}

#[unsafe(export_name = "?_Fput@?$num_put@DV?$ostreambuf_iterator@DU?$char_traits@D@std@@@std@@@std@@AEBA?AV?$ostreambuf_iterator@DU?$char_traits@D@std@@@2@V32@AEAVios_base@2@DPEBD_K@Z")]
pub unsafe extern "C" fn num_put_priv_fput(
    this: *const NumPut,
    out: *mut OstreambufIterator,
    it: *const OstreambufIterator,
    ios: *mut IosBase,
    fill: u8,
    buf: *const u8,
    count: usize,
) -> *mut OstreambufIterator {
    // SAFETY: delegates to `_Iput` with immutable cast.
    unsafe { num_put_priv_iput(this, out, it, ios, fill, buf.cast_mut(), count) }
}

#[unsafe(export_name = "?_Ifmt@?$num_put@DV?$ostreambuf_iterator@DU?$char_traits@D@std@@@std@@@std@@AEBAPEADPEADPEBDH@Z")]
pub unsafe extern "C" fn num_put_priv_ifmt(_this: *const NumPut, fmt: *mut u8, spec: *const u8, flags: i32) -> *mut u8 {
    if fmt.is_null() {
        return fmt;
    }
    let mut i = 0usize;
    // SAFETY: caller's format buffer (at least 16 bytes) and `spec`.
    unsafe {
        *fmt.add(i) = b'%';
        i += 1;
        if flags & ios::fmtflags::SHOWPOS != 0 {
            *fmt.add(i) = b'+';
            i += 1;
        }
        if flags & ios::fmtflags::SHOWBASE != 0 {
            *fmt.add(i) = b'#';
            i += 1;
        }
        if !spec.is_null() {
            let mut s = 0usize;
            while *spec.add(s) != 0 && *spec.add(s) != b'd' && *spec.add(s) != b'u' {
                *fmt.add(i) = *spec.add(s);
                i += 1;
                s += 1;
            }
            let base = flags & ios::fmtflags::BASEFIELD;
            *fmt.add(i) = if base == ios::fmtflags::OCT {
                b'o'
            } else if base == ios::fmtflags::HEX {
                if flags & ios::fmtflags::UPPERCASE != 0 { b'X' } else { b'x' }
            } else if *spec.add(s) != 0 {
                *spec.add(s)
            } else {
                b'd'
            };
            i += 1;
        }
        *fmt.add(i) = 0;
    }
    fmt
}

#[unsafe(export_name = "?_Ffmt@?$num_put@DV?$ostreambuf_iterator@DU?$char_traits@D@std@@@std@@@std@@AEBAPEADPEADDH@Z")]
pub unsafe extern "C" fn num_put_priv_ffmt(_this: *const NumPut, fmt: *mut u8, spec: u8, flags: i32) -> *mut u8 {
    if fmt.is_null() {
        return fmt;
    }
    let mut i = 0usize;
    // SAFETY: caller's format buffer (at least 16 bytes).
    unsafe {
        *fmt.add(i) = b'%';
        i += 1;
        if flags & ios::fmtflags::SHOWPOS != 0 {
            *fmt.add(i) = b'+';
            i += 1;
        }
        if flags & ios::fmtflags::SHOWPOINT != 0 {
            *fmt.add(i) = b'#';
            i += 1;
        }
        *fmt.add(i) = b'.';
        i += 1;
        *fmt.add(i) = b'*';
        i += 1;
        if spec != 0 {
            *fmt.add(i) = spec;
            i += 1;
        }
        let ff = flags & ios::fmtflags::FLOATFIELD;
        let upper = flags & ios::fmtflags::UPPERCASE != 0;
        *fmt.add(i) = match ff {
            ios::fmtflags::FIXED => b'f',
            ios::fmtflags::SCIENTIFIC => {
                if upper {
                    b'E'
                } else {
                    b'e'
                }
            }
            ios::fmtflags::FLOATFIELD => {
                if upper {
                    b'A'
                } else {
                    b'a'
                }
            }
            _ => {
                if upper {
                    b'G'
                } else {
                    b'g'
                }
            }
        };
        i += 1;
        *fmt.add(i) = 0;
    }
    fmt
}

// ----- std::num_get<char, istreambuf_iterator<char>> (16 bytes) ----------------------------

/// 14-slot vtable of `std::num_get<char>` (`??0?$num_get@DV...@Z.yaml`):
/// 0 dtor, 1 _Incref, 2 _Decref, then 11 `do_get` overloads in REVERSE declaration order!
#[repr(C)]
pub struct NumGetVtable {
    pub dtor: unsafe extern "C" fn(*mut NumGet, u32) -> *mut NumGet,
    pub incref: unsafe extern "C" fn(*mut Facet),
    pub decref: unsafe extern "C" fn(*mut Facet) -> *mut Facet,
    pub do_get_ptr: unsafe extern "C" fn(
        *const NumGet,
        *mut IstreambufIterator,
        *const IstreambufIterator,
        *const IstreambufIterator,
        *mut IosBase,
        *mut i32,
        *mut *mut u8,
    ) -> *mut IstreambufIterator,
    pub do_get_ldouble: unsafe extern "C" fn(
        *const NumGet,
        *mut IstreambufIterator,
        *const IstreambufIterator,
        *const IstreambufIterator,
        *mut IosBase,
        *mut i32,
        *mut f64,
    ) -> *mut IstreambufIterator,
    pub do_get_double: unsafe extern "C" fn(
        *const NumGet,
        *mut IstreambufIterator,
        *const IstreambufIterator,
        *const IstreambufIterator,
        *mut IosBase,
        *mut i32,
        *mut f64,
    ) -> *mut IstreambufIterator,
    pub do_get_float: unsafe extern "C" fn(
        *const NumGet,
        *mut IstreambufIterator,
        *const IstreambufIterator,
        *const IstreambufIterator,
        *mut IosBase,
        *mut i32,
        *mut f32,
    ) -> *mut IstreambufIterator,
    pub do_get_ullong: unsafe extern "C" fn(
        *const NumGet,
        *mut IstreambufIterator,
        *const IstreambufIterator,
        *const IstreambufIterator,
        *mut IosBase,
        *mut i32,
        *mut u64,
    ) -> *mut IstreambufIterator,
    pub do_get_llong: unsafe extern "C" fn(
        *const NumGet,
        *mut IstreambufIterator,
        *const IstreambufIterator,
        *const IstreambufIterator,
        *mut IosBase,
        *mut i32,
        *mut i64,
    ) -> *mut IstreambufIterator,
    pub do_get_ulong: unsafe extern "C" fn(
        *const NumGet,
        *mut IstreambufIterator,
        *const IstreambufIterator,
        *const IstreambufIterator,
        *mut IosBase,
        *mut i32,
        *mut u32,
    ) -> *mut IstreambufIterator,
    pub do_get_long: unsafe extern "C" fn(
        *const NumGet,
        *mut IstreambufIterator,
        *const IstreambufIterator,
        *const IstreambufIterator,
        *mut IosBase,
        *mut i32,
        *mut i32,
    ) -> *mut IstreambufIterator,
    pub do_get_uint: unsafe extern "C" fn(
        *const NumGet,
        *mut IstreambufIterator,
        *const IstreambufIterator,
        *const IstreambufIterator,
        *mut IosBase,
        *mut i32,
        *mut u32,
    ) -> *mut IstreambufIterator,
    pub do_get_ushort: unsafe extern "C" fn(
        *const NumGet,
        *mut IstreambufIterator,
        *const IstreambufIterator,
        *const IstreambufIterator,
        *mut IosBase,
        *mut i32,
        *mut u16,
    ) -> *mut IstreambufIterator,
    pub do_get_bool: unsafe extern "C" fn(
        *const NumGet,
        *mut IstreambufIterator,
        *const IstreambufIterator,
        *const IstreambufIterator,
        *mut IosBase,
        *mut i32,
        *mut bool,
    ) -> *mut IstreambufIterator,
}

// SAFETY: read-only vtable.
unsafe impl Sync for NumGetVtable {}

/// `std::num_get<char, istreambuf_iterator<char>>` (16 bytes).
#[repr(C)]
pub struct NumGet {
    pub vptr: *const NumGetVtable,
    pub refs: AtomicI32,
}

const _: () = assert!(core::mem::size_of::<NumGet>() == ios::sizes::NUM_GET);

// SAFETY: static classic instance is read-only.
unsafe impl Sync for NumGet {}

static CLASSIC_NUM_GET: NumGet = NumGet { vptr: &NUM_GET_VTABLE, refs: AtomicI32::new(1) };

/// Resolve `num_get<char>` from `loc`, falling back to `CLASSIC_NUM_GET`.
pub(crate) unsafe fn resolve_num_get(loc: *const Locale) -> *const NumGet {
    let id = ID_NUM_GET_CHAR.0.load(Ordering::Acquire);
    // SAFETY: valid `Locale`.
    let f = unsafe { lookup_facet(loc, id) };
    if !f.is_null() { f.cast() } else { &CLASSIC_NUM_GET }
}

unsafe extern "C" fn num_get_deleting_dtor(this: *mut NumGet, flags: u32) -> *mut NumGet {
    if flags & 1 != 0 {
        // SAFETY: object allocated via `operator new` (`malloc`).
        unsafe { free(this.cast()) };
    }
    this
}

#[unsafe(export_name = "?do_get@?$num_get@DV?$istreambuf_iterator@DU?$char_traits@D@std@@@std@@@std@@MEBA?AV?$istreambuf_iterator@DU?$char_traits@D@std@@@2@V32@0AEAVios_base@2@AEAHAEA_N@Z")]
pub unsafe extern "C" fn num_get_do_get_bool(
    _this: *const NumGet,
    out: *mut IstreambufIterator,
    first: *const IstreambufIterator,
    _last: *const IstreambufIterator,
    ios: *mut IosBase,
    err: *mut i32,
    val: *mut bool,
) -> *mut IstreambufIterator {
    // SAFETY: caller's pointers.
    unsafe {
        let punct = read_numpunct(ios);
        let mut src = IterSource::new(*first);
        let mut st = *err;
        *val = numfmt::parse_bool(&mut src, (*ios).fmtfl, &punct.as_punct(), &mut st);
        *err = st;
        out.write(src.into_iter());
    }
    out
}

#[unsafe(export_name = "?do_get@?$num_get@DV?$istreambuf_iterator@DU?$char_traits@D@std@@@std@@@std@@MEBA?AV?$istreambuf_iterator@DU?$char_traits@D@std@@@2@V32@0AEAVios_base@2@AEAHAEAG@Z")]
pub unsafe extern "C" fn num_get_do_get_ushort(
    _this: *const NumGet,
    out: *mut IstreambufIterator,
    first: *const IstreambufIterator,
    _last: *const IstreambufIterator,
    ios: *mut IosBase,
    err: *mut i32,
    val: *mut u16,
) -> *mut IstreambufIterator {
    // SAFETY: caller's pointers.
    unsafe {
        let punct = read_numpunct(ios);
        let mut src = IterSource::new(*first);
        let mut st = *err;
        *val =
            numfmt::parse_unsigned(&mut src, (*ios).fmtfl, &punct.as_punct(), u16::MAX as u64, &mut st, false) as u16;
        *err = st;
        out.write(src.into_iter());
    }
    out
}

#[unsafe(export_name = "?do_get@?$num_get@DV?$istreambuf_iterator@DU?$char_traits@D@std@@@std@@@std@@MEBA?AV?$istreambuf_iterator@DU?$char_traits@D@std@@@2@V32@0AEAVios_base@2@AEAHAEAI@Z")]
pub unsafe extern "C" fn num_get_do_get_uint(
    _this: *const NumGet,
    out: *mut IstreambufIterator,
    first: *const IstreambufIterator,
    _last: *const IstreambufIterator,
    ios: *mut IosBase,
    err: *mut i32,
    val: *mut u32,
) -> *mut IstreambufIterator {
    // SAFETY: caller's pointers.
    unsafe {
        let punct = read_numpunct(ios);
        let mut src = IterSource::new(*first);
        let mut st = *err;
        *val =
            numfmt::parse_unsigned(&mut src, (*ios).fmtfl, &punct.as_punct(), u32::MAX as u64, &mut st, false) as u32;
        *err = st;
        out.write(src.into_iter());
    }
    out
}

#[unsafe(export_name = "?do_get@?$num_get@DV?$istreambuf_iterator@DU?$char_traits@D@std@@@std@@@std@@MEBA?AV?$istreambuf_iterator@DU?$char_traits@D@std@@@2@V32@0AEAVios_base@2@AEAHAEAJ@Z")]
pub unsafe extern "C" fn num_get_do_get_long(
    _this: *const NumGet,
    out: *mut IstreambufIterator,
    first: *const IstreambufIterator,
    _last: *const IstreambufIterator,
    ios: *mut IosBase,
    err: *mut i32,
    val: *mut i32,
) -> *mut IstreambufIterator {
    // SAFETY: caller's pointers.
    unsafe {
        let punct = read_numpunct(ios);
        let mut src = IterSource::new(*first);
        let mut st = *err;
        *val =
            numfmt::parse_signed(&mut src, (*ios).fmtfl, &punct.as_punct(), i32::MIN as i64, i32::MAX as i64, &mut st)
                as i32;
        *err = st;
        out.write(src.into_iter());
    }
    out
}

#[unsafe(export_name = "?do_get@?$num_get@DV?$istreambuf_iterator@DU?$char_traits@D@std@@@std@@@std@@MEBA?AV?$istreambuf_iterator@DU?$char_traits@D@std@@@2@V32@0AEAVios_base@2@AEAHAEAK@Z")]
pub unsafe extern "C" fn num_get_do_get_ulong(
    this: *const NumGet,
    out: *mut IstreambufIterator,
    first: *const IstreambufIterator,
    last: *const IstreambufIterator,
    ios: *mut IosBase,
    err: *mut i32,
    val: *mut u32,
) -> *mut IstreambufIterator {
    // SAFETY: `unsigned long` and `unsigned int` are both 32-bit on Windows x64.
    unsafe { num_get_do_get_uint(this, out, first, last, ios, err, val) }
}

#[unsafe(export_name = "?do_get@?$num_get@DV?$istreambuf_iterator@DU?$char_traits@D@std@@@std@@@std@@MEBA?AV?$istreambuf_iterator@DU?$char_traits@D@std@@@2@V32@0AEAVios_base@2@AEAHAEA_J@Z")]
pub unsafe extern "C" fn num_get_do_get_llong(
    _this: *const NumGet,
    out: *mut IstreambufIterator,
    first: *const IstreambufIterator,
    _last: *const IstreambufIterator,
    ios: *mut IosBase,
    err: *mut i32,
    val: *mut i64,
) -> *mut IstreambufIterator {
    // SAFETY: caller's pointers.
    unsafe {
        let punct = read_numpunct(ios);
        let mut src = IterSource::new(*first);
        let mut st = *err;
        *val = numfmt::parse_signed(&mut src, (*ios).fmtfl, &punct.as_punct(), i64::MIN, i64::MAX, &mut st);
        *err = st;
        out.write(src.into_iter());
    }
    out
}

#[unsafe(export_name = "?do_get@?$num_get@DV?$istreambuf_iterator@DU?$char_traits@D@std@@@std@@@std@@MEBA?AV?$istreambuf_iterator@DU?$char_traits@D@std@@@2@V32@0AEAVios_base@2@AEAHAEA_K@Z")]
pub unsafe extern "C" fn num_get_do_get_ullong(
    _this: *const NumGet,
    out: *mut IstreambufIterator,
    first: *const IstreambufIterator,
    _last: *const IstreambufIterator,
    ios: *mut IosBase,
    err: *mut i32,
    val: *mut u64,
) -> *mut IstreambufIterator {
    // SAFETY: caller's pointers.
    unsafe {
        let punct = read_numpunct(ios);
        let mut src = IterSource::new(*first);
        let mut st = *err;
        *val = numfmt::parse_unsigned(&mut src, (*ios).fmtfl, &punct.as_punct(), u64::MAX, &mut st, false);
        *err = st;
        out.write(src.into_iter());
    }
    out
}

#[unsafe(export_name = "?do_get@?$num_get@DV?$istreambuf_iterator@DU?$char_traits@D@std@@@std@@@std@@MEBA?AV?$istreambuf_iterator@DU?$char_traits@D@std@@@2@V32@0AEAVios_base@2@AEAHAEAM@Z")]
pub unsafe extern "C" fn num_get_do_get_float(
    _this: *const NumGet,
    out: *mut IstreambufIterator,
    first: *const IstreambufIterator,
    _last: *const IstreambufIterator,
    ios: *mut IosBase,
    err: *mut i32,
    val: *mut f32,
) -> *mut IstreambufIterator {
    // SAFETY: caller's pointers.
    unsafe {
        let punct = read_numpunct(ios);
        let mut src = IterSource::new(*first);
        let mut st = *err;
        let d = numfmt::parse_float(&mut src, (*ios).fmtfl, &punct.as_punct(), &mut st);
        *val = numfmt::narrow_to_f32(d, &mut st);
        *err = st;
        out.write(src.into_iter());
    }
    out
}

#[unsafe(export_name = "?do_get@?$num_get@DV?$istreambuf_iterator@DU?$char_traits@D@std@@@std@@@std@@MEBA?AV?$istreambuf_iterator@DU?$char_traits@D@std@@@2@V32@0AEAVios_base@2@AEAHAEAN@Z")]
pub unsafe extern "C" fn num_get_do_get_double(
    _this: *const NumGet,
    out: *mut IstreambufIterator,
    first: *const IstreambufIterator,
    _last: *const IstreambufIterator,
    ios: *mut IosBase,
    err: *mut i32,
    val: *mut f64,
) -> *mut IstreambufIterator {
    // SAFETY: caller's pointers.
    unsafe {
        let punct = read_numpunct(ios);
        let mut src = IterSource::new(*first);
        let mut st = *err;
        *val = numfmt::parse_float(&mut src, (*ios).fmtfl, &punct.as_punct(), &mut st);
        *err = st;
        out.write(src.into_iter());
    }
    out
}

#[unsafe(export_name = "?do_get@?$num_get@DV?$istreambuf_iterator@DU?$char_traits@D@std@@@std@@@std@@MEBA?AV?$istreambuf_iterator@DU?$char_traits@D@std@@@2@V32@0AEAVios_base@2@AEAHAEAO@Z")]
pub unsafe extern "C" fn num_get_do_get_ldouble(
    this: *const NumGet,
    out: *mut IstreambufIterator,
    first: *const IstreambufIterator,
    last: *const IstreambufIterator,
    ios: *mut IosBase,
    err: *mut i32,
    val: *mut f64,
) -> *mut IstreambufIterator {
    // SAFETY: `long double` is `double` on Windows x64.
    unsafe { num_get_do_get_double(this, out, first, last, ios, err, val) }
}

#[unsafe(export_name = "?do_get@?$num_get@DV?$istreambuf_iterator@DU?$char_traits@D@std@@@std@@@std@@MEBA?AV?$istreambuf_iterator@DU?$char_traits@D@std@@@2@V32@0AEAVios_base@2@AEAHAEAPEAX@Z")]
pub unsafe extern "C" fn num_get_do_get_ptr(
    _this: *const NumGet,
    out: *mut IstreambufIterator,
    first: *const IstreambufIterator,
    _last: *const IstreambufIterator,
    ios: *mut IosBase,
    err: *mut i32,
    val: *mut *mut u8,
) -> *mut IstreambufIterator {
    // SAFETY: caller's pointers.
    unsafe {
        let punct = read_numpunct(ios);
        let mut src = IterSource::new(*first);
        let mut st = *err;
        let addr = numfmt::parse_unsigned(&mut src, (*ios).fmtfl, &punct.as_punct(), u64::MAX, &mut st, true);
        *val = addr as usize as *mut u8;
        *err = st;
        out.write(src.into_iter());
    }
    out
}

#[unsafe(export_name = "??_7?$num_get@DV?$istreambuf_iterator@DU?$char_traits@D@std@@@std@@@std@@6B@")]
pub static NUM_GET_VTABLE: NumGetVtable = NumGetVtable {
    dtor: num_get_deleting_dtor,
    incref: facet_incref,
    decref: facet_decref,
    do_get_ptr: num_get_do_get_ptr,
    do_get_ldouble: num_get_do_get_ldouble,
    do_get_double: num_get_do_get_double,
    do_get_float: num_get_do_get_float,
    do_get_ullong: num_get_do_get_ullong,
    do_get_llong: num_get_do_get_llong,
    do_get_ulong: num_get_do_get_ulong,
    do_get_long: num_get_do_get_long,
    do_get_uint: num_get_do_get_uint,
    do_get_ushort: num_get_do_get_ushort,
    do_get_bool: num_get_do_get_bool,
};

macro_rules! num_get_wrappers {
    ($($export:literal $fn:ident $slot:ident $ty:ty;)*) => {$(
        #[unsafe(export_name = $export)]
        pub unsafe extern "C" fn $fn(
            this: *const NumGet,
            out: *mut IstreambufIterator,
            first: *const IstreambufIterator,
            last: *const IstreambufIterator,
            ios: *mut IosBase,
            err: *mut i32,
            val: *mut $ty,
        ) -> *mut IstreambufIterator {
            // SAFETY: virtual dispatch through `num_get` vtable.
            unsafe { ((*(*this).vptr).$slot)(this, out, first, last, ios, err, val) }
        }
    )*};
}

num_get_wrappers! {
    "?get@?$num_get@DV?$istreambuf_iterator@DU?$char_traits@D@std@@@std@@@std@@QEBA?AV?$istreambuf_iterator@DU?$char_traits@D@std@@@2@V32@0AEAVios_base@2@AEAHAEA_N@Z" num_get_get_bool do_get_bool bool;
    "?get@?$num_get@DV?$istreambuf_iterator@DU?$char_traits@D@std@@@std@@@std@@QEBA?AV?$istreambuf_iterator@DU?$char_traits@D@std@@@2@V32@0AEAVios_base@2@AEAHAEAG@Z" num_get_get_ushort do_get_ushort u16;
    "?get@?$num_get@DV?$istreambuf_iterator@DU?$char_traits@D@std@@@std@@@std@@QEBA?AV?$istreambuf_iterator@DU?$char_traits@D@std@@@2@V32@0AEAVios_base@2@AEAHAEAI@Z" num_get_get_uint do_get_uint u32;
    "?get@?$num_get@DV?$istreambuf_iterator@DU?$char_traits@D@std@@@std@@@std@@QEBA?AV?$istreambuf_iterator@DU?$char_traits@D@std@@@2@V32@0AEAVios_base@2@AEAHAEAJ@Z" num_get_get_long do_get_long i32;
    "?get@?$num_get@DV?$istreambuf_iterator@DU?$char_traits@D@std@@@std@@@std@@QEBA?AV?$istreambuf_iterator@DU?$char_traits@D@std@@@2@V32@0AEAVios_base@2@AEAHAEAK@Z" num_get_get_ulong do_get_ulong u32;
    "?get@?$num_get@DV?$istreambuf_iterator@DU?$char_traits@D@std@@@std@@@std@@QEBA?AV?$istreambuf_iterator@DU?$char_traits@D@std@@@2@V32@0AEAVios_base@2@AEAHAEA_J@Z" num_get_get_llong do_get_llong i64;
    "?get@?$num_get@DV?$istreambuf_iterator@DU?$char_traits@D@std@@@std@@@std@@QEBA?AV?$istreambuf_iterator@DU?$char_traits@D@std@@@2@V32@0AEAVios_base@2@AEAHAEA_K@Z" num_get_get_ullong do_get_ullong u64;
    "?get@?$num_get@DV?$istreambuf_iterator@DU?$char_traits@D@std@@@std@@@std@@QEBA?AV?$istreambuf_iterator@DU?$char_traits@D@std@@@2@V32@0AEAVios_base@2@AEAHAEAM@Z" num_get_get_float do_get_float f32;
    "?get@?$num_get@DV?$istreambuf_iterator@DU?$char_traits@D@std@@@std@@@std@@QEBA?AV?$istreambuf_iterator@DU?$char_traits@D@std@@@2@V32@0AEAVios_base@2@AEAHAEAN@Z" num_get_get_double do_get_double f64;
    "?get@?$num_get@DV?$istreambuf_iterator@DU?$char_traits@D@std@@@std@@@std@@QEBA?AV?$istreambuf_iterator@DU?$char_traits@D@std@@@2@V32@0AEAVios_base@2@AEAHAEAO@Z" num_get_get_ldouble do_get_ldouble f64;
    "?get@?$num_get@DV?$istreambuf_iterator@DU?$char_traits@D@std@@@std@@@std@@QEBA?AV?$istreambuf_iterator@DU?$char_traits@D@std@@@2@V32@0AEAVios_base@2@AEAHAEAPEAX@Z" num_get_get_ptr do_get_ptr *mut u8;
}

#[unsafe(export_name = "??0?$num_get@DV?$istreambuf_iterator@DU?$char_traits@D@std@@@std@@@std@@QEAA@_K@Z")]
pub unsafe extern "C" fn num_get_ctor(this: *mut NumGet, refs: usize) -> *mut NumGet {
    // SAFETY: caller's 16-byte `NumGet`.
    unsafe { this.write(NumGet { vptr: &NUM_GET_VTABLE, refs: AtomicI32::new(refs as i32) }) };
    this
}

#[unsafe(export_name = "??0?$num_get@DV?$istreambuf_iterator@DU?$char_traits@D@std@@@std@@@std@@QEAA@AEBV_Locinfo@1@_K@Z")]
pub unsafe extern "C" fn num_get_ctor_locinfo(this: *mut NumGet, _li: *const Locinfo, refs: usize) -> *mut NumGet {
    // SAFETY: caller's `NumGet`.
    unsafe { num_get_ctor(this, refs) }
}

#[unsafe(export_name = "??_F?$num_get@DV?$istreambuf_iterator@DU?$char_traits@D@std@@@std@@@std@@QEAAXXZ")]
pub unsafe extern "C" fn num_get_default_ctor(this: *mut NumGet) {
    // SAFETY: caller's `NumGet`.
    unsafe { num_get_ctor(this, 0) };
}

#[unsafe(export_name = "??1?$num_get@DV?$istreambuf_iterator@DU?$char_traits@D@std@@@std@@@std@@MEAA@XZ")]
pub extern "C" fn num_get_dtor(_this: *mut NumGet) {}

#[unsafe(export_name = "?_Init@?$num_get@DV?$istreambuf_iterator@DU?$char_traits@D@std@@@std@@@std@@IEAAXAEBV_Locinfo@2@@Z")]
pub extern "C" fn num_get_init(_this: *mut NumGet, _li: *const Locinfo) {}

#[unsafe(export_name = "?_Getcat@?$num_get@DV?$istreambuf_iterator@DU?$char_traits@D@std@@@std@@@std@@SA_KPEAPEBVfacet@locale@2@PEBV42@@Z")]
pub unsafe extern "C" fn num_get_getcat(pf: *mut *const Facet, _loc: *const Locale) -> usize {
    // SAFETY: `pf` is non-null, so reading `*pf` checks whether the caller wants a new facet.
    if !pf.is_null() && unsafe { (*pf).is_null() } {
        // SAFETY: allocate `NumGet` on CRT heap.
        let mem = unsafe { malloc(core::mem::size_of::<NumGet>()) }.cast::<NumGet>();
        if !mem.is_null() {
            // SAFETY: construct with `refs = 0`.
            unsafe {
                num_get_ctor(mem, 0);
                *pf = mem.cast();
            }
        }
    }
    ios::LOCALE_CAT_NUMERIC as usize
}

// Private parsing helper exports (`_Getifld`, `_Getffld`, `_Getffldx` and their `_Src` digit tables).
#[unsafe(export_name = "?_Src@?1??_Getifld@?$num_get@DV?$istreambuf_iterator@DU?$char_traits@D@std@@@std@@@std@@AEBAHPEADAEAV?$istreambuf_iterator@DU?$char_traits@D@std@@@3@1HAEBVlocale@3@@Z@4QBDB")]
pub static NUM_GET_IFLD_SRC: [u8; 27] = *b"0123456789abcdefABCDEF+-xX\0";

#[unsafe(export_name = "?_Src@?1??_Getffld@?$num_get@DV?$istreambuf_iterator@DU?$char_traits@D@std@@@std@@@std@@AEBAHPEADAEAV?$istreambuf_iterator@DU?$char_traits@D@std@@@3@1AEAVios_base@3@PEAH@Z@4QBDB")]
pub static NUM_GET_FFLD_SRC: [u8; 16] = *b"0123456789-+Ee.\0";

#[unsafe(export_name = "?_Src@?1??_Getffldx@?$num_get@DV?$istreambuf_iterator@DU?$char_traits@D@std@@@std@@@std@@AEBAHPEADAEAV?$istreambuf_iterator@DU?$char_traits@D@std@@@3@1AEAVios_base@3@PEAH@Z@4QBDB")]
pub static NUM_GET_FFLDX_SRC: [u8; 29] = *b"0123456789abcdefABCDEF-+PpXx\0";

#[unsafe(export_name = "?_Getifld@?$num_get@DV?$istreambuf_iterator@DU?$char_traits@D@std@@@std@@@std@@AEBAHPEADAEAV?$istreambuf_iterator@DU?$char_traits@D@std@@@2@1HAEBVlocale@2@@Z")]
pub unsafe extern "C" fn num_get_priv_getifld(
    _this: *const NumGet,
    ac: *mut u8,
    first: *mut IstreambufIterator,
    _last: *mut IstreambufIterator,
    flags: i32,
    _loc: *const Locale,
) -> i32 {
    if ac.is_null() || first.is_null() {
        return 0;
    }
    let mut n = 0usize;
    let base = match flags & ios::fmtflags::BASEFIELD {
        ios::fmtflags::OCT => 8,
        ios::fmtflags::HEX => 16,
        ios::fmtflags::DEC => 10,
        _ => 0,
    };
    // SAFETY: caller's iterator and scratch buffer (32+ bytes).
    unsafe {
        let mut src = IterSource::new(*first);
        if let Some(c) = src.peek()
            && (c == b'+' || c == b'-')
        {
            *ac.add(n) = c;
            n += 1;
            src.bump();
        }
        while n < 30 {
            let Some(c) = src.peek() else { break };
            let ok =
                c.is_ascii_digit() || ((base == 16 || base == 0) && (c.is_ascii_hexdigit() || c == b'x' || c == b'X'));
            if !ok {
                break;
            }
            *ac.add(n) = c;
            n += 1;
            src.bump();
        }
        *ac.add(n) = 0;
        *first = src.into_iter();
    }
    base
}

#[unsafe(export_name = "?_Getffld@?$num_get@DV?$istreambuf_iterator@DU?$char_traits@D@std@@@std@@@std@@AEBAHPEADAEAV?$istreambuf_iterator@DU?$char_traits@D@std@@@2@1AEAVios_base@2@PEAH@Z")]
pub unsafe extern "C" fn num_get_priv_getffld(
    _this: *const NumGet,
    ac: *mut u8,
    first: *mut IstreambufIterator,
    _last: *mut IstreambufIterator,
    _ios: *mut IosBase,
    phex: *mut i32,
) -> i32 {
    if !phex.is_null() {
        // SAFETY: caller's `int*`.
        unsafe { *phex = 0 };
    }
    if ac.is_null() || first.is_null() {
        return 0;
    }
    let mut n = 0usize;
    // SAFETY: caller's iterator and scratch buffer.
    unsafe {
        let mut src = IterSource::new(*first);
        while n < 40 {
            let Some(c) = src.peek() else { break };
            if !(c.is_ascii_digit() || matches!(c, b'+' | b'-' | b'.' | b'e' | b'E')) {
                break;
            }
            *ac.add(n) = c;
            n += 1;
            src.bump();
        }
        *ac.add(n) = 0;
        *first = src.into_iter();
    }
    0
}

#[unsafe(export_name = "?_Getffldx@?$num_get@DV?$istreambuf_iterator@DU?$char_traits@D@std@@@std@@@std@@AEBAHPEADAEAV?$istreambuf_iterator@DU?$char_traits@D@std@@@2@1AEAVios_base@2@PEAH@Z")]
pub unsafe extern "C" fn num_get_priv_getffldx(
    this: *const NumGet,
    ac: *mut u8,
    first: *mut IstreambufIterator,
    last: *mut IstreambufIterator,
    ios: *mut IosBase,
    phex: *mut i32,
) -> i32 {
    // SAFETY: delegates to `_Getffld`.
    unsafe { num_get_priv_getffld(this, ac, first, last, ios, phex) }
}
