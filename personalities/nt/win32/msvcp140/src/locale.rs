//! `std::locale`, `std::locale::_Locimp`, `std::locale::facet`, `std::_Facet_base`,
//! `std::locale::id`, `std::_Yarn<char>`, exported facet IDs, and `std::_Locinfo`
//! (`?classic@locale@std@@SAAEBV12@XZ.yaml`, `??0_Locinfo@std@@QEAA@PEBD@Z.yaml`).

use crate::exceptions::{calloc, free, malloc, throw_bad_locale_name};
use crate::threads;
use core::sync::atomic::{AtomicI32, AtomicPtr, AtomicUsize, Ordering};
use poly_msvcp::ctype;
use poly_msvcp::ios;

#[cfg_attr(target_arch = "x86", link(name = "ucrtbase", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "ucrtbase", kind = "raw-dylib"))]
unsafe extern "C" {
    fn localeconv() -> *const u8;
}

/// Read a NUL-terminated C string as a byte slice (excluding the NUL).
///
/// # Safety
/// `p` is non-null and NUL-terminated.
pub(crate) unsafe fn cstr_bytes<'a>(p: *const u8) -> &'a [u8] {
    let mut len = 0usize;
    // SAFETY: caller guarantees NUL-terminated string.
    unsafe {
        while *p.add(len) != 0 {
            len += 1;
        }
        core::slice::from_raw_parts(p, len)
    }
}

/// Allocate a NUL-terminated copy of `bytes` using `ucrtbase::malloc`.
unsafe fn dup_cstr(bytes: &[u8]) -> *mut u8 {
    // SAFETY: CRT heap allocation.
    let p = unsafe { malloc(bytes.len() + 1) };
    if !p.is_null() {
        // SAFETY: `p` has `bytes.len() + 1` bytes.
        unsafe {
            core::ptr::copy_nonoverlapping(bytes.as_ptr(), p, bytes.len());
            *p.add(bytes.len()) = 0;
        }
    }
    p
}

// ----- std::_Yarn<char> (16 bytes: char* _Myptr at 0, char _Nul at 8) -----------------------

static STATIC_C_NAME: &[u8] = b"C\0";
static STATIC_STAR_NAME: &[u8] = b"*\0";

/// `std::_Yarn<char>` (16 bytes).
#[repr(C)]
pub struct Yarn {
    pub ptr: *mut u8,
    pub nul: u8,
}

const _: () = assert!(core::mem::size_of::<Yarn>() == 16);

// SAFETY: only static immutable instances are shared across threads.
unsafe impl Sync for Yarn {}

impl Yarn {
    pub const fn empty() -> Self {
        Self { ptr: core::ptr::null_mut(), nul: 0 }
    }

    pub const fn from_static(s: &'static [u8]) -> Self {
        Self { ptr: s.as_ptr().cast_mut(), nul: 0 }
    }

    pub unsafe fn free_owned(&mut self) {
        if !self.ptr.is_null()
            && !core::ptr::eq(self.ptr, STATIC_C_NAME.as_ptr())
            && !core::ptr::eq(self.ptr, STATIC_STAR_NAME.as_ptr())
        {
            // SAFETY: heap-allocated by `dup_cstr` or `operator new`.
            unsafe { free(self.ptr) };
        }
        self.ptr = core::ptr::null_mut();
    }

    pub unsafe fn assign_bytes(&mut self, bytes: &[u8]) {
        // SAFETY: release previous owned buffer if any.
        unsafe { self.free_owned() };
        if !bytes.is_empty() {
            // SAFETY: allocate NUL-terminated copy.
            self.ptr = unsafe { dup_cstr(bytes) };
        }
    }

    pub fn c_str(&self) -> *const u8 {
        if self.ptr.is_null() { &raw const self.nul } else { self.ptr }
    }
}

#[unsafe(export_name = "??4?$_Yarn@D@std@@QEAAAEAV01@PEBD@Z")]
pub unsafe extern "C" fn yarn_assign_cstr(this: *mut Yarn, s: *const u8) -> *mut Yarn {
    // SAFETY: valid `Yarn` object.
    let y = unsafe { &mut *this };
    if s.is_null() {
        // SAFETY: releases owned buffer.
        unsafe { y.free_owned() };
    } else if !core::ptr::eq(y.ptr, s) {
        // SAFETY: `s` is NUL-terminated.
        let bytes = unsafe { cstr_bytes(s) };
        // SAFETY: copies into owned buffer.
        unsafe { y.assign_bytes(bytes) };
    }
    this
}

#[unsafe(export_name = "?c_str@?$_Yarn@D@std@@QEBAPEBDXZ")]
pub unsafe extern "C" fn yarn_c_str(this: *const Yarn) -> *const u8 {
    // SAFETY: valid `Yarn` object.
    unsafe { (*this).c_str() }
}

// ----- std::_Facet_base & std::locale::facet -----------------------------------------------

/// 3-slot vtable of `std::_Facet_base` (`?classic@locale@std@@SAAEBV12@XZ.yaml`):
/// 0: scalar deleting destructor, 1: `_Incref()`, 2: `_Decref()`.
#[repr(C)]
pub struct FacetVtable {
    pub dtor: unsafe extern "C" fn(*mut Facet, u32) -> *mut Facet,
    pub incref: unsafe extern "C" fn(*mut Facet),
    pub decref: unsafe extern "C" fn(*mut Facet) -> *mut Facet,
}

// SAFETY: read-only function pointer table.
unsafe impl Sync for FacetVtable {}

/// `std::locale::facet` (16 bytes: vptr at 0, `long _Myrefs` at 8).
#[repr(C)]
pub struct Facet {
    pub vptr: *const FacetVtable,
    pub refs: AtomicI32,
}

const _: () = assert!(core::mem::size_of::<Facet>() == ios::sizes::LOCALE_FACET);

/// Call virtual `_Incref()` on a facet pointer.
///
/// # Safety
/// `f` is a valid `_Facet_base`-derived object.
pub(crate) unsafe fn facet_v_incref(f: *mut Facet) {
    if !f.is_null() {
        // SAFETY: slot 1 of `_Facet_base` vtable.
        unsafe { ((*(*f).vptr).incref)(f) };
    }
}

/// Call virtual `_Decref()` on a facet pointer, deleting it through slot 0 if it returns non-null.
///
/// # Safety
/// `f` is a valid `_Facet_base`-derived object.
pub(crate) unsafe fn facet_v_decref_and_delete(f: *mut Facet) {
    if !f.is_null() {
        // SAFETY: slot 2 (`_Decref`), then slot 0 (deleting destructor with flags=1) if last ref.
        unsafe {
            let dead = ((*(*f).vptr).decref)(f);
            if !dead.is_null() {
                ((*(*dead).vptr).dtor)(dead, 1);
            }
        }
    }
}

unsafe extern "C" fn facet_base_deleting_dtor(this: *mut Facet, flags: u32) -> *mut Facet {
    if flags & 1 != 0 {
        // SAFETY: object allocated via `operator new` (`malloc`).
        unsafe { free(this.cast()) };
    }
    this
}

unsafe extern "C" fn facet_base_noop_incref(_this: *mut Facet) {}

unsafe extern "C" fn facet_base_noop_decref(_this: *mut Facet) -> *mut Facet {
    core::ptr::null_mut()
}

#[unsafe(export_name = "??_7_Facet_base@std@@6B@")]
pub static FACET_BASE_VTABLE: FacetVtable =
    FacetVtable { dtor: facet_base_deleting_dtor, incref: facet_base_noop_incref, decref: facet_base_noop_decref };

#[unsafe(export_name = "??0_Facet_base@std@@QEAA@XZ")]
pub unsafe extern "C" fn facet_base_ctor(this: *mut Facet) -> *mut Facet {
    // SAFETY: caller's `_Facet_base` storage (at least 8 bytes).
    unsafe { (*this).vptr = &FACET_BASE_VTABLE };
    this
}

#[unsafe(export_name = "??0_Facet_base@std@@QEAA@AEBV01@@Z")]
pub unsafe extern "C" fn facet_base_copy_ctor(this: *mut Facet, _other: *const Facet) -> *mut Facet {
    // SAFETY: caller's `_Facet_base` storage.
    unsafe { facet_base_ctor(this) }
}

#[unsafe(export_name = "??1_Facet_base@std@@UEAA@XZ")]
pub extern "C" fn facet_base_dtor(_this: *mut Facet) {}

#[unsafe(export_name = "??4_Facet_base@std@@QEAAAEAV01@AEBV01@@Z")]
pub extern "C" fn facet_base_assign(this: *mut Facet, _other: *const Facet) -> *mut Facet {
    this
}

#[unsafe(export_name = "?_Incref@facet@locale@std@@UEAAXXZ")]
pub unsafe extern "C" fn facet_incref(this: *mut Facet) {
    // SAFETY: valid `locale::facet` object.
    unsafe { (*this).refs.fetch_add(1, Ordering::AcqRel) };
}

#[unsafe(export_name = "?_Decref@facet@locale@std@@UEAAPEAV_Facet_base@3@XZ")]
pub unsafe extern "C" fn facet_decref(this: *mut Facet) -> *mut Facet {
    // SAFETY: valid `locale::facet` object.
    let prev = unsafe { (*this).refs.fetch_sub(1, Ordering::AcqRel) };
    if prev <= 1 { this } else { core::ptr::null_mut() }
}

static FACET_VTABLE: FacetVtable =
    FacetVtable { dtor: facet_base_deleting_dtor, incref: facet_incref, decref: facet_decref };

#[unsafe(export_name = "??0facet@locale@std@@IEAA@_K@Z")]
pub unsafe extern "C" fn facet_ctor(this: *mut Facet, refs: usize) -> *mut Facet {
    // SAFETY: caller's 16-byte `locale::facet` storage.
    unsafe {
        (*this).vptr = &FACET_VTABLE;
        (*this).refs = AtomicI32::new(refs as i32);
    }
    this
}

#[unsafe(export_name = "??1facet@locale@std@@MEAA@XZ")]
pub extern "C" fn facet_dtor(_this: *mut Facet) {}

#[unsafe(export_name = "?_Getcat@facet@locale@std@@SA_KPEAPEBV123@PEBV23@@Z")]
pub extern "C" fn facet_getcat(_pf: *mut *const Facet, _loc: *const Locale) -> usize {
    usize::MAX
}

// ----- std::locale::id & exported facet IDs ------------------------------------------------

/// `std::locale::id` (8 bytes: `size_t _Id`).
#[repr(C)]
pub struct LocaleId(pub AtomicUsize);

const _: () = assert!(core::mem::size_of::<LocaleId>() == ios::sizes::LOCALE_ID);

impl LocaleId {
    pub const fn new(v: usize) -> Self {
        Self(AtomicUsize::new(v))
    }

    pub fn get_index(&self) -> usize {
        let cur = self.0.load(Ordering::Acquire);
        if cur != 0 {
            return cur;
        }
        threads::lockit_ctor_kind(0);
        let again = self.0.load(Ordering::Acquire);
        let id = if again != 0 {
            again
        } else {
            let next = (ID_CNT.fetch_add(1, Ordering::AcqRel) + 1) as usize;
            self.0.store(next, Ordering::Release);
            next
        };
        threads::lockit_dtor_kind(0);
        id
    }
}

#[unsafe(export_name = "?_Id_cnt@id@locale@std@@0HA")]
pub static ID_CNT: AtomicI32 = AtomicI32::new(ios::facet_ids::INITIAL_ID_CNT);

#[unsafe(export_name = "??0id@locale@std@@QEAA@_K@Z")]
pub unsafe extern "C" fn locale_id_ctor(this: *mut LocaleId, val: usize) -> *mut LocaleId {
    // SAFETY: caller's 8-byte `locale::id`.
    unsafe { this.write(LocaleId::new(val)) };
    this
}

#[unsafe(export_name = "??Bid@locale@std@@QEAA_KXZ")]
pub unsafe extern "C" fn locale_id_to_usize(this: *mut LocaleId) -> usize {
    // SAFETY: valid `locale::id`.
    unsafe { (*this).get_index() }
}

// Pre-allocated library facet IDs (1..=4).
#[unsafe(export_name = "?id@?$ctype@D@std@@2V0locale@2@A")]
pub static ID_CTYPE_CHAR: LocaleId = LocaleId::new(ios::facet_ids::CTYPE_CHAR);
#[unsafe(export_name = "?id@?$ctype@G@std@@2V0locale@2@A")]
pub static ID_CTYPE_USHORT: LocaleId = LocaleId::new(ios::facet_ids::CTYPE_USHORT);
#[unsafe(export_name = "?id@?$ctype@_W@std@@2V0locale@2@A")]
pub static ID_CTYPE_WCHAR: LocaleId = LocaleId::new(ios::facet_ids::CTYPE_WCHAR);
#[unsafe(export_name = "?id@?$codecvt@DDU_Mbstatet@@@std@@2V0locale@2@A")]
pub static ID_CODECVT_CHAR: LocaleId = LocaleId::new(ios::facet_ids::CODECVT_CHAR);

// Lazily allocated facet IDs (start at 0).
#[unsafe(export_name = "?id@?$numpunct@D@std@@2V0locale@2@A")]
pub static ID_NUMPUNCT_CHAR: LocaleId = LocaleId::new(0);
#[unsafe(export_name = "?id@?$num_put@DV?$ostreambuf_iterator@DU?$char_traits@D@std@@@std@@@std@@2V0locale@2@A")]
pub static ID_NUM_PUT_CHAR: LocaleId = LocaleId::new(0);
#[unsafe(export_name = "?id@?$num_get@DV?$istreambuf_iterator@DU?$char_traits@D@std@@@std@@@std@@2V0locale@2@A")]
pub static ID_NUM_GET_CHAR: LocaleId = LocaleId::new(0);

macro_rules! lazy_ids {
    ($($export:literal $name:ident;)*) => {$(
        #[unsafe(export_name = $export)]
        pub static $name: LocaleId = LocaleId::new(0);
    )*};
}

lazy_ids! {
    "?id@?$codecvt@_WDU_Mbstatet@@@std@@2V0locale@2@A" ID_CODECVT_WCHAR;
    "?id@?$collate@D@std@@2V0locale@2@A" ID_COLLATE_CHAR;
    "?id@?$collate@_W@std@@2V0locale@2@A" ID_COLLATE_WCHAR;
    "?id@?$messages@D@std@@2V0locale@2@A" ID_MESSAGES_CHAR;
    "?id@?$money_get@DV?$istreambuf_iterator@DU?$char_traits@D@std@@@std@@@std@@2V0locale@2@A" ID_MONEY_GET_CHAR;
    "?id@?$money_put@DV?$ostreambuf_iterator@DU?$char_traits@D@std@@@std@@@std@@2V0locale@2@A" ID_MONEY_PUT_CHAR;
    "?id@?$moneypunct@D$00@std@@2V0locale@2@A" ID_MONEYPUNCT_CHAR_INTL;
    "?id@?$moneypunct@D$0A@@std@@2V0locale@2@A" ID_MONEYPUNCT_CHAR;
    "?id@?$num_get@_WV?$istreambuf_iterator@_WU?$char_traits@_W@std@@@std@@@std@@2V0locale@2@A" ID_NUM_GET_WCHAR;
    "?id@?$num_put@_WV?$ostreambuf_iterator@_WU?$char_traits@_W@std@@@std@@@std@@2V0locale@2@A" ID_NUM_PUT_WCHAR;
    "?id@?$numpunct@_W@std@@2V0locale@2@A" ID_NUMPUNCT_WCHAR;
    "?id@?$time_get@DV?$istreambuf_iterator@DU?$char_traits@D@std@@@std@@@std@@2V0locale@2@A" ID_TIME_GET_CHAR;
    "?id@?$time_get@_WV?$istreambuf_iterator@_WU?$char_traits@_W@std@@@std@@@std@@2V0locale@2@A" ID_TIME_GET_WCHAR;
    "?id@?$time_put@DV?$ostreambuf_iterator@DU?$char_traits@D@std@@@std@@@std@@2V0locale@2@A" ID_TIME_PUT_CHAR;
    "?id@?$time_put@_WV?$ostreambuf_iterator@_WU?$char_traits@_W@std@@@std@@@std@@2V0locale@2@A" ID_TIME_PUT_WCHAR;
}

// ----- std::locale::_Locimp (56 bytes) & std::locale (16 bytes) ----------------------------

/// `std::locale::_Locimp` (56 bytes, `?classic@locale@std@@SAAEBV12@XZ.yaml`):
/// 0 vptr, 8 `_Myrefs`, 16 `_Facetvec`, 24 `_Facetcount`, 32 `_Catmask`, 36 `_Xparent`, 40 `_Name`.
#[repr(C)]
pub struct Locimp {
    pub base: Facet,
    pub facetvec: *mut *mut Facet,
    pub facetcount: usize,
    pub catmask: i32,
    pub xparent: bool,
    pub name: Yarn,
}

const _: () = assert!(core::mem::size_of::<Locimp>() == ios::sizes::LOCIMP);
const _: () = assert!(core::mem::offset_of!(Locimp, facetvec) == 16);
const _: () = assert!(core::mem::offset_of!(Locimp, facetcount) == 24);
const _: () = assert!(core::mem::offset_of!(Locimp, catmask) == 32);
const _: () = assert!(core::mem::offset_of!(Locimp, xparent) == 36);
const _: () = assert!(core::mem::offset_of!(Locimp, name) == 40);

// SAFETY: `CLASSIC_LOCIMP` is read-only apart from its atomic refcount.
unsafe impl Sync for Locimp {}

/// `std::locale` (16 bytes: 8 unused at 0, `_Ptr` at 8).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Locale {
    pub _pad: usize,
    pub ptr: *mut Locimp,
}

const _: () = assert!(core::mem::size_of::<Locale>() == ios::sizes::LOCALE);
const _: () = assert!(core::mem::offset_of!(Locale, ptr) == 8);

// SAFETY: `CLASSIC_LOCALE` points at the static `CLASSIC_LOCIMP`.
unsafe impl Sync for Locale {}

unsafe extern "C" fn locimp_deleting_dtor(this: *mut Facet, flags: u32) -> *mut Facet {
    // SAFETY: `this` is a `Locimp`.
    unsafe {
        locimp_dtor(this.cast());
        if flags & 1 != 0 && !core::ptr::eq(this.cast::<Locimp>(), &raw const CLASSIC_LOCIMP) {
            free(this.cast());
        }
    }
    this
}

static LOCIMP_VTABLE: FacetVtable =
    FacetVtable { dtor: locimp_deleting_dtor, incref: facet_incref, decref: facet_decref };

static CLASSIC_LOCIMP: Locimp = Locimp {
    base: Facet { vptr: &LOCIMP_VTABLE, refs: AtomicI32::new(1) },
    facetvec: core::ptr::null_mut(),
    facetcount: 0,
    catmask: ios::LOCALE_CAT_ALL,
    xparent: false,
    name: Yarn::from_static(STATIC_C_NAME),
};

static CLASSIC_LOCALE: Locale = Locale { _pad: 0, ptr: (&raw const CLASSIC_LOCIMP).cast_mut() };

#[unsafe(export_name = "?_Clocptr@_Locimp@locale@std@@0PEAV123@EA")]
pub static CLOCPTR: AtomicPtr<Locimp> = AtomicPtr::new((&raw const CLASSIC_LOCIMP).cast_mut());

static GLOBAL_LOCIMP: AtomicPtr<Locimp> = AtomicPtr::new((&raw const CLASSIC_LOCIMP).cast_mut());

/// Look up a facet by `id` in `loc` (checking global locale if transparent), or null if absent.
pub(crate) unsafe fn lookup_facet(loc: *const Locale, id: usize) -> *mut Facet {
    if id == 0 || loc.is_null() {
        return core::ptr::null_mut();
    }
    // SAFETY: valid `Locale` and `Locimp`.
    let imp = unsafe { (*loc).ptr };
    if imp.is_null() {
        return core::ptr::null_mut();
    }
    // SAFETY: read `_Facetvec` / `_Facetcount`.
    unsafe {
        if id < (*imp).facetcount && !(*imp).facetvec.is_null() {
            let f = *(*imp).facetvec.add(id);
            if !f.is_null() {
                return f;
            }
        }
        if (*imp).xparent {
            let g = GLOBAL_LOCIMP.load(Ordering::Acquire);
            if !g.is_null() && id < (*g).facetcount && !(*g).facetvec.is_null() {
                return *(*g).facetvec.add(id);
            }
        }
    }
    core::ptr::null_mut()
}

/// Allocate a heap `std::locale` copying the current global locale (increments refcount).
pub(crate) unsafe fn new_heap_global_locale() -> *mut Locale {
    // SAFETY: CRT heap allocation for 16-byte `Locale`.
    let loc = unsafe { malloc(core::mem::size_of::<Locale>()) }.cast::<Locale>();
    if !loc.is_null() {
        let imp = locale_init(true);
        // SAFETY: freshly allocated `Locale`.
        unsafe { loc.write(Locale { _pad: 0, ptr: imp }) };
    }
    loc
}

/// Copy a `Locale` into `out`, incrementing its `_Locimp`'s refcount.
pub(crate) unsafe fn copy_locale_into(out: *mut Locale, src: *const Locale) -> *mut Locale {
    // SAFETY: valid source `Locale`.
    let imp = unsafe { (*src).ptr };
    if !imp.is_null() {
        // SAFETY: valid `Locimp`.
        unsafe { facet_v_incref(imp.cast()) };
    }
    // SAFETY: valid `out` storage.
    unsafe { out.write(Locale { _pad: 0, ptr: imp }) };
    out
}

/// Replace `*dst` with a copy of `*src` (proper refcount inc/dec).
pub(crate) unsafe fn assign_locale(dst: *mut Locale, src: *const Locale) {
    // SAFETY: valid `Locale` pointers.
    unsafe {
        let old = (*dst).ptr;
        let new = (*src).ptr;
        if old == new {
            return;
        }
        if !new.is_null() {
            facet_v_incref(new.cast());
        }
        (*dst).ptr = new;
        if !old.is_null() {
            facet_v_decref_and_delete(old.cast());
        }
    }
}

/// Destroy and free a heap `Locale` allocated by `new_heap_global_locale`.
pub(crate) unsafe fn delete_heap_locale(loc: *mut Locale) {
    if !loc.is_null() {
        // SAFETY: valid heap `Locale`.
        unsafe {
            let imp = (*loc).ptr;
            if !imp.is_null() {
                facet_v_decref_and_delete(imp.cast());
            }
            free(loc.cast());
        }
    }
}

#[unsafe(export_name = "??0_Locimp@locale@std@@AEAA@_N@Z")]
pub unsafe extern "C" fn locimp_ctor_bool(this: *mut Locimp, transparent: bool) -> *mut Locimp {
    // SAFETY: caller's 56-byte `Locimp`.
    unsafe {
        this.write(Locimp {
            base: Facet { vptr: &LOCIMP_VTABLE, refs: AtomicI32::new(1) },
            facetvec: core::ptr::null_mut(),
            facetcount: 0,
            catmask: 0,
            xparent: transparent,
            name: Yarn::empty(),
        });
        (*this).name.assign_bytes(b"*");
    }
    this
}

#[unsafe(export_name = "??0_Locimp@locale@std@@AEAA@AEBV012@@Z")]
pub unsafe extern "C" fn locimp_ctor_copy(this: *mut Locimp, other: *const Locimp) -> *mut Locimp {
    // SAFETY: valid `other` and uninitialised `this`.
    unsafe {
        let count = (*other).facetcount;
        let vec = if count > 0 && !(*other).facetvec.is_null() {
            let bytes = count * core::mem::size_of::<*mut Facet>();
            let mem = malloc(bytes).cast::<*mut Facet>();
            if !mem.is_null() {
                for i in 0..count {
                    let f = *(*other).facetvec.add(i);
                    *mem.add(i) = f;
                    facet_v_incref(f);
                }
            }
            mem
        } else {
            core::ptr::null_mut()
        };
        let mut name = Yarn::empty();
        let src_name = cstr_bytes((*other).name.c_str());
        name.assign_bytes(src_name);
        this.write(Locimp {
            base: Facet { vptr: &LOCIMP_VTABLE, refs: AtomicI32::new(1) },
            facetvec: vec,
            facetcount: if vec.is_null() { 0 } else { count },
            catmask: (*other).catmask,
            xparent: (*other).xparent,
            name,
        });
    }
    this
}

#[unsafe(export_name = "??1_Locimp@locale@std@@MEAA@XZ")]
pub unsafe extern "C" fn locimp_dtor(this: *mut Locimp) {
    // SAFETY: valid `Locimp`.
    unsafe {
        if !(*this).facetvec.is_null() {
            for i in 0..(*this).facetcount {
                let f = *(*this).facetvec.add(i);
                facet_v_decref_and_delete(f);
            }
            free((*this).facetvec.cast());
            (*this).facetvec = core::ptr::null_mut();
            (*this).facetcount = 0;
        }
        (*this).name.free_owned();
    }
}

#[unsafe(export_name = "?_New_Locimp@_Locimp@locale@std@@CAPEAV123@_N@Z")]
pub unsafe extern "C" fn locimp_new_bool(transparent: bool) -> *mut Locimp {
    // SAFETY: heap allocation for 56-byte `Locimp`.
    let mem = unsafe { malloc(core::mem::size_of::<Locimp>()) }.cast::<Locimp>();
    if !mem.is_null() {
        // SAFETY: construct in newly allocated block.
        unsafe { locimp_ctor_bool(mem, transparent) };
    }
    mem
}

#[unsafe(export_name = "?_New_Locimp@_Locimp@locale@std@@CAPEAV123@AEBV123@@Z")]
pub unsafe extern "C" fn locimp_new_copy(other: *const Locimp) -> *mut Locimp {
    // SAFETY: heap allocation for 56-byte `Locimp`.
    let mem = unsafe { malloc(core::mem::size_of::<Locimp>()) }.cast::<Locimp>();
    if !mem.is_null() {
        // SAFETY: construct copy in newly allocated block.
        unsafe { locimp_ctor_copy(mem, other) };
    }
    mem
}

#[unsafe(export_name = "?_Addfac@_Locimp@locale@std@@AEAAXPEAVfacet@23@_K@Z")]
pub unsafe extern "C" fn locimp_addfac(this: *mut Locimp, fac: *mut Facet, id: usize) {
    threads::lockit_ctor_kind(0);
    // SAFETY: valid `Locimp` under locale lock.
    unsafe {
        if id >= (*this).facetcount {
            let new_count = id + 1;
            let new_vec = calloc(new_count, core::mem::size_of::<*mut Facet>()).cast::<*mut Facet>();
            if new_vec.is_null() {
                threads::lockit_dtor_kind(0);
                return;
            }
            if !(*this).facetvec.is_null() {
                core::ptr::copy_nonoverlapping((*this).facetvec, new_vec, (*this).facetcount);
                free((*this).facetvec.cast());
            }
            (*this).facetvec = new_vec;
            (*this).facetcount = new_count;
        }
        let slot = (*this).facetvec.add(id);
        let old = *slot;
        facet_v_incref(fac);
        *slot = fac;
        facet_v_decref_and_delete(old);
    }
    threads::lockit_dtor_kind(0);
}

#[unsafe(export_name = "?_Makeloc@_Locimp@locale@std@@CAPEAV123@AEBV_Locinfo@3@HPEAV123@PEBV23@@Z")]
pub unsafe extern "C" fn locimp_makeloc(
    li: *const Locinfo,
    cats: i32,
    imp: *mut Locimp,
    other: *const Locale,
) -> *mut Locimp {
    // SAFETY: valid `_Locinfo` and `Locimp`.
    unsafe {
        let name = cstr_bytes(locinfo_getname(li));
        if other.is_null() && name == b"*" && cats != 0 {
            throw_bad_locale_name();
        }
        if !imp.is_null() {
            (*imp).catmask = cats;
            (*imp).name.assign_bytes(name);
        }
    }
    imp
}

#[unsafe(export_name = "?_Makewloc@_Locimp@locale@std@@CAXAEBV_Locinfo@3@HPEAV123@PEBV23@@Z")]
pub extern "C" fn locimp_makewloc(_li: *const Locinfo, _cats: i32, _imp: *mut Locimp, _other: *const Locale) {}

#[unsafe(export_name = "?_Makeushloc@_Locimp@locale@std@@CAXAEBV_Locinfo@3@HPEAV123@PEBV23@@Z")]
pub extern "C" fn locimp_makeushloc(_li: *const Locinfo, _cats: i32, _imp: *mut Locimp, _other: *const Locale) {}

#[unsafe(export_name = "?_Makexloc@_Locimp@locale@std@@CAXAEBV_Locinfo@3@HPEAV123@PEBV23@@Z")]
pub extern "C" fn locimp_makexloc(_li: *const Locinfo, _cats: i32, _imp: *mut Locimp, _other: *const Locale) {}

#[unsafe(export_name = "?classic@locale@std@@SAAEBV12@XZ")]
pub extern "C" fn locale_classic() -> *const Locale {
    &CLASSIC_LOCALE
}

#[unsafe(export_name = "?_Getgloballocale@locale@std@@CAPEAV_Locimp@12@XZ")]
pub extern "C" fn locale_getgloballocale() -> *mut Locimp {
    GLOBAL_LOCIMP.load(Ordering::Acquire)
}

#[unsafe(export_name = "?_Setgloballocale@locale@std@@CAXPEAX@Z")]
pub extern "C" fn locale_setgloballocale(ptr: *mut Locimp) {
    GLOBAL_LOCIMP.store(ptr, Ordering::Release);
}

#[unsafe(export_name = "?_Init@locale@std@@CAPEAV_Locimp@12@_N@Z")]
pub extern "C" fn locale_init(do_incref: bool) -> *mut Locimp {
    threads::lockit_ctor_kind(0);
    let imp = GLOBAL_LOCIMP.load(Ordering::Acquire);
    if do_incref && !imp.is_null() {
        // SAFETY: global `Locimp` is live under the locale lock.
        unsafe { facet_v_incref(imp.cast()) };
    }
    threads::lockit_dtor_kind(0);
    imp
}

#[unsafe(export_name = "?global@locale@std@@SA?AV12@AEBV12@@Z")]
pub unsafe extern "C" fn locale_global(out: *mut Locale, new_loc: *const Locale) -> *mut Locale {
    threads::lockit_ctor_kind(0);
    // SAFETY: valid `new_loc` and `out` sret storage under the locale lock.
    unsafe {
        let new_imp = (*new_loc).ptr;
        let prev_imp = GLOBAL_LOCIMP.load(Ordering::Acquire);
        if prev_imp != new_imp {
            if !new_imp.is_null() {
                facet_v_incref(new_imp.cast());
            }
            GLOBAL_LOCIMP.store(new_imp, Ordering::Release);
            // `out` takes ownership of `prev_imp`'s global reference.
            out.write(Locale { _pad: 0, ptr: prev_imp });
        } else {
            if !prev_imp.is_null() {
                facet_v_incref(prev_imp.cast());
            }
            out.write(Locale { _pad: 0, ptr: prev_imp });
        }
    }
    threads::lockit_dtor_kind(0);
    out
}

#[unsafe(export_name = "?empty@locale@std@@SA?AV12@XZ")]
pub unsafe extern "C" fn locale_empty(out: *mut Locale) -> *mut Locale {
    // SAFETY: construct a transparent `Locimp` and return by sret.
    unsafe {
        let imp = locimp_new_bool(true);
        out.write(Locale { _pad: 0, ptr: imp });
    }
    out
}

// ----- std::_Locinfo (104 bytes) -----------------------------------------------------------

/// `_Ctypevec` (32 bytes, `??0_Locinfo@std@@QEAA@PEBD@Z.yaml`).
#[repr(C)]
pub struct Ctypevec {
    pub page: u32,
    pub _pad: u32,
    pub table: *const i16,
    pub delfl: i32,
    pub _pad2: u32,
    pub locale_name: *mut u8,
}

const _: () = assert!(core::mem::size_of::<Ctypevec>() == ios::sizes::CTYPEVEC);

/// `_Cvtvec` (44 bytes, `??0_Locinfo@std@@QEAA@PEBD@Z.yaml`).
#[repr(C)]
pub struct Cvtvec {
    pub page: u32,
    pub mbcurmax: u32,
    pub isclocale: i32,
    pub isleadbyte: [u8; 32],
}

const _: () = assert!(core::mem::size_of::<Cvtvec>() == ios::sizes::CVTVEC);

/// `_Collvec` (16 bytes, `??0_Locinfo@std@@QEAA@PEBD@Z.yaml`).
#[repr(C)]
pub struct Collvec {
    pub page: u32,
    pub _pad: u32,
    pub locale_name: *mut u8,
}

const _: () = assert!(core::mem::size_of::<Collvec>() == ios::sizes::COLLVEC);

/// `_Timevec` (8 bytes: `void* _Timeptr`).
#[repr(C)]
pub struct Timevec {
    pub ptr: *mut u8,
}

/// `std::_Locinfo` (104 bytes). Only the size is part of the binary interface.
#[repr(C)]
pub struct Locinfo {
    lock: i32,
    _pad: u32,
    name: Yarn,
    _rest: [u8; 80],
}

const _: () = assert!(core::mem::size_of::<Locinfo>() == ios::sizes::LOCINFO);

static W_DAYS: [u16; 86] = [
    b':' as u16,
    b'S' as u16,
    b'u' as u16,
    b'n' as u16,
    b':' as u16,
    b'S' as u16,
    b'u' as u16,
    b'n' as u16,
    b'd' as u16,
    b'a' as u16,
    b'y' as u16,
    b':' as u16,
    b'M' as u16,
    b'o' as u16,
    b'n' as u16,
    b':' as u16,
    b'M' as u16,
    b'o' as u16,
    b'n' as u16,
    b'd' as u16,
    b'a' as u16,
    b'y' as u16,
    b':' as u16,
    b'T' as u16,
    b'u' as u16,
    b'e' as u16,
    b':' as u16,
    b'T' as u16,
    b'u' as u16,
    b'e' as u16,
    b's' as u16,
    b'd' as u16,
    b'a' as u16,
    b'y' as u16,
    b':' as u16,
    b'W' as u16,
    b'e' as u16,
    b'd' as u16,
    b':' as u16,
    b'W' as u16,
    b'e' as u16,
    b'd' as u16,
    b'n' as u16,
    b'e' as u16,
    b's' as u16,
    b'd' as u16,
    b'a' as u16,
    b'y' as u16,
    b':' as u16,
    b'T' as u16,
    b'h' as u16,
    b'u' as u16,
    b':' as u16,
    b'T' as u16,
    b'h' as u16,
    b'u' as u16,
    b'r' as u16,
    b's' as u16,
    b'd' as u16,
    b'a' as u16,
    b'y' as u16,
    b':' as u16,
    b'F' as u16,
    b'r' as u16,
    b'i' as u16,
    b':' as u16,
    b'F' as u16,
    b'r' as u16,
    b'i' as u16,
    b'd' as u16,
    b'a' as u16,
    b'y' as u16,
    b':' as u16,
    b'S' as u16,
    b'a' as u16,
    b't' as u16,
    b':' as u16,
    b'S' as u16,
    b'a' as u16,
    b't' as u16,
    b'u' as u16,
    b'r' as u16,
    b'd' as u16,
    b'a' as u16,
    b'y' as u16,
    0,
];

static W_MONTHS: [u16; 135] = [
    b':' as u16,
    b'J' as u16,
    b'a' as u16,
    b'n' as u16,
    b':' as u16,
    b'J' as u16,
    b'a' as u16,
    b'n' as u16,
    b'u' as u16,
    b'a' as u16,
    b'r' as u16,
    b'y' as u16,
    b':' as u16,
    b'F' as u16,
    b'e' as u16,
    b'b' as u16,
    b':' as u16,
    b'F' as u16,
    b'e' as u16,
    b'b' as u16,
    b'r' as u16,
    b'u' as u16,
    b'a' as u16,
    b'r' as u16,
    b'y' as u16,
    b':' as u16,
    b'M' as u16,
    b'a' as u16,
    b'r' as u16,
    b':' as u16,
    b'M' as u16,
    b'a' as u16,
    b'r' as u16,
    b'c' as u16,
    b'h' as u16,
    b':' as u16,
    b'A' as u16,
    b'p' as u16,
    b'r' as u16,
    b':' as u16,
    b'A' as u16,
    b'p' as u16,
    b'r' as u16,
    b'i' as u16,
    b'l' as u16,
    b':' as u16,
    b'M' as u16,
    b'a' as u16,
    b'y' as u16,
    b':' as u16,
    b'M' as u16,
    b'a' as u16,
    b'y' as u16,
    b':' as u16,
    b'J' as u16,
    b'u' as u16,
    b'n' as u16,
    b':' as u16,
    b'J' as u16,
    b'u' as u16,
    b'n' as u16,
    b'e' as u16,
    b':' as u16,
    b'J' as u16,
    b'u' as u16,
    b'l' as u16,
    b':' as u16,
    b'J' as u16,
    b'u' as u16,
    b'l' as u16,
    b'y' as u16,
    b':' as u16,
    b'A' as u16,
    b'u' as u16,
    b'g' as u16,
    b':' as u16,
    b'A' as u16,
    b'u' as u16,
    b'g' as u16,
    b'u' as u16,
    b's' as u16,
    b't' as u16,
    b':' as u16,
    b'S' as u16,
    b'e' as u16,
    b'p' as u16,
    b':' as u16,
    b'S' as u16,
    b'e' as u16,
    b'p' as u16,
    b't' as u16,
    b'e' as u16,
    b'm' as u16,
    b'b' as u16,
    b'e' as u16,
    b'r' as u16,
    b':' as u16,
    b'O' as u16,
    b'c' as u16,
    b't' as u16,
    b':' as u16,
    b'O' as u16,
    b'c' as u16,
    b't' as u16,
    b'o' as u16,
    b'b' as u16,
    b'e' as u16,
    b'r' as u16,
    b':' as u16,
    b'N' as u16,
    b'o' as u16,
    b'v' as u16,
    b':' as u16,
    b'N' as u16,
    b'o' as u16,
    b'v' as u16,
    b'e' as u16,
    b'm' as u16,
    b'b' as u16,
    b'e' as u16,
    b'r' as u16,
    b':' as u16,
    b'D' as u16,
    b'e' as u16,
    b'c' as u16,
    b':' as u16,
    b'D' as u16,
    b'e' as u16,
    b'c' as u16,
    b'e' as u16,
    b'm' as u16,
    b'b' as u16,
    b'e' as u16,
    b'r' as u16,
    0,
];

unsafe fn init_locinfo(this: *mut Locinfo, _cats: i32, name: *const u8) {
    // SAFETY: caller's 104-byte `_Locinfo`.
    unsafe {
        if name.is_null() {
            throw_bad_locale_name();
        }
        let bytes = cstr_bytes(name);
        threads::lockit_ctor_kind(0);
        this.write(Locinfo { lock: 0, _pad: 0, name: Yarn::empty(), _rest: [0; 80] });
        if ios::locinfo::is_c_locale_name(bytes) && bytes != b"*" {
            (*this).name.assign_bytes(b"C");
        } else {
            (*this).name.assign_bytes(b"*");
        }
    }
}

#[unsafe(export_name = "??0_Locinfo@std@@QEAA@PEBD@Z")]
pub unsafe extern "C" fn locinfo_ctor_name(this: *mut Locinfo, name: *const u8) -> *mut Locinfo {
    // SAFETY: caller's `_Locinfo`.
    unsafe { init_locinfo(this, ios::LOCALE_CAT_ALL, name) };
    this
}

#[unsafe(export_name = "??0_Locinfo@std@@QEAA@HPEBD@Z")]
pub unsafe extern "C" fn locinfo_ctor_cat_name(this: *mut Locinfo, cats: i32, name: *const u8) -> *mut Locinfo {
    // SAFETY: caller's `_Locinfo`.
    unsafe { init_locinfo(this, cats, name) };
    this
}

#[unsafe(export_name = "??_F_Locinfo@std@@QEAAXXZ")]
pub unsafe extern "C" fn locinfo_ctor_default(this: *mut Locinfo) {
    // SAFETY: caller's `_Locinfo`.
    unsafe { init_locinfo(this, ios::LOCALE_CAT_ALL, STATIC_C_NAME.as_ptr()) };
}

#[unsafe(export_name = "??1_Locinfo@std@@QEAA@XZ")]
pub unsafe extern "C" fn locinfo_dtor(this: *mut Locinfo) {
    // SAFETY: valid `_Locinfo`.
    unsafe { (*this).name.free_owned() };
    threads::lockit_dtor_kind(0);
}

#[unsafe(export_name = "?_Locinfo_ctor@_Locinfo@std@@SAXPEAV12@PEBD@Z")]
pub unsafe extern "C" fn locinfo_static_ctor_name(this: *mut Locinfo, name: *const u8) {
    // SAFETY: caller's `_Locinfo`.
    unsafe { init_locinfo(this, ios::LOCALE_CAT_ALL, name) };
}

#[unsafe(export_name = "?_Locinfo_ctor@_Locinfo@std@@SAXPEAV12@HPEBD@Z")]
pub unsafe extern "C" fn locinfo_static_ctor_cat_name(this: *mut Locinfo, cats: i32, name: *const u8) {
    // SAFETY: caller's `_Locinfo`.
    unsafe { init_locinfo(this, cats, name) };
}

#[unsafe(export_name = "?_Locinfo_dtor@_Locinfo@std@@SAXPEAV12@@Z")]
pub unsafe extern "C" fn locinfo_static_dtor(this: *mut Locinfo) {
    // SAFETY: caller's `_Locinfo`.
    unsafe { locinfo_dtor(this) };
}

#[unsafe(export_name = "?_Addcats@_Locinfo@std@@QEAAAEAV12@HPEBD@Z")]
pub unsafe extern "C" fn locinfo_addcats(this: *mut Locinfo, _cats: i32, name: *const u8) -> *mut Locinfo {
    if name.is_null() {
        // SAFETY: throws `std::runtime_error("bad locale name")`.
        unsafe { throw_bad_locale_name() };
    }
    // SAFETY: valid `_Locinfo` and NUL-terminated `name`.
    unsafe {
        let bytes = cstr_bytes(name);
        if !ios::locinfo::is_c_locale_name(bytes) || bytes == b"*" {
            (*this).name.assign_bytes(b"*");
        }
    }
    this
}

#[unsafe(export_name = "?_Locinfo_Addcats@_Locinfo@std@@SAAEAV12@PEAV12@HPEBD@Z")]
pub unsafe extern "C" fn locinfo_static_addcats(this: *mut Locinfo, cats: i32, name: *const u8) -> *mut Locinfo {
    // SAFETY: forwards to `_Addcats`.
    unsafe { locinfo_addcats(this, cats, name) }
}

#[unsafe(export_name = "?_Getname@_Locinfo@std@@QEBAPEBDXZ")]
pub unsafe extern "C" fn locinfo_getname(this: *const Locinfo) -> *const u8 {
    // SAFETY: valid `_Locinfo`.
    let p = unsafe { (*this).name.c_str() };
    // SAFETY: non-null C string.
    if unsafe { *p } == 0 { STATIC_C_NAME.as_ptr() } else { p }
}

#[unsafe(export_name = "?_Getlconv@_Locinfo@std@@QEBAPEBUlconv@@XZ")]
pub extern "C" fn locinfo_getlconv(_this: *const Locinfo) -> *const u8 {
    // SAFETY: `ucrtbase::localeconv` returns the C-locale `lconv` table.
    unsafe { localeconv() }
}

#[unsafe(export_name = "?_Getfalse@_Locinfo@std@@QEBAPEBDXZ")]
pub extern "C" fn locinfo_getfalse(_this: *const Locinfo) -> *const u8 {
    ios::locinfo::FALSE_STR.as_ptr()
}

#[unsafe(export_name = "?_Gettrue@_Locinfo@std@@QEBAPEBDXZ")]
pub extern "C" fn locinfo_gettrue(_this: *const Locinfo) -> *const u8 {
    ios::locinfo::TRUE_STR.as_ptr()
}

#[unsafe(export_name = "?_Getdays@_Locinfo@std@@QEBAPEBDXZ")]
pub extern "C" fn locinfo_getdays(_this: *const Locinfo) -> *const u8 {
    ios::locinfo::DAYS.as_ptr()
}

#[unsafe(export_name = "?_Getmonths@_Locinfo@std@@QEBAPEBDXZ")]
pub extern "C" fn locinfo_getmonths(_this: *const Locinfo) -> *const u8 {
    ios::locinfo::MONTHS.as_ptr()
}

#[unsafe(export_name = "?_W_Getdays@_Locinfo@std@@QEBAPEBGXZ")]
pub extern "C" fn locinfo_w_getdays(_this: *const Locinfo) -> *const u16 {
    W_DAYS.as_ptr()
}

#[unsafe(export_name = "?_W_Getmonths@_Locinfo@std@@QEBAPEBGXZ")]
pub extern "C" fn locinfo_w_getmonths(_this: *const Locinfo) -> *const u16 {
    W_MONTHS.as_ptr()
}

#[unsafe(export_name = "?_Getdateorder@_Locinfo@std@@QEBAHXZ")]
pub extern "C" fn locinfo_getdateorder(_this: *const Locinfo) -> i32 {
    ios::locinfo::DATEORDER_MDY
}

/// `_Getctype()`: returns a 32-byte `_Ctypevec` by sret with a heap copy of the 256-entry
/// C-locale table (`delfl = 1`, `page = 0`, `locale_name = null`).
#[unsafe(export_name = "?_Getctype@_Locinfo@std@@QEBA?AU_Ctypevec@@XZ")]
pub unsafe extern "C" fn locinfo_getctype(_this: *const Locinfo, out: *mut Ctypevec) -> *mut Ctypevec {
    let bytes = ctype::TABLE_SIZE * core::mem::size_of::<i16>();
    // SAFETY: CRT heap allocation for 256-entry table (`delfl = 1` tells caller to `free()`).
    let copy = unsafe { malloc(bytes) }.cast::<i16>();
    let (table, delfl) = if copy.is_null() {
        (ctype::CLASSIC_TABLE.as_ptr(), 0)
    } else {
        // SAFETY: `copy` has 512 bytes.
        unsafe { core::ptr::copy_nonoverlapping(ctype::CLASSIC_TABLE.as_ptr(), copy, ctype::TABLE_SIZE) };
        (copy as *const i16, 1)
    };
    // SAFETY: caller's sret storage.
    unsafe {
        out.write(Ctypevec { page: 0, _pad: 0, table, delfl, _pad2: 0, locale_name: core::ptr::null_mut() });
    }
    out
}

#[unsafe(export_name = "?_Getcvt@_Locinfo@std@@QEBA?AU_Cvtvec@@XZ")]
pub unsafe extern "C" fn locinfo_getcvt(_this: *const Locinfo, out: *mut Cvtvec) -> *mut Cvtvec {
    // SAFETY: caller's sret storage.
    unsafe { out.write(Cvtvec { page: 0, mbcurmax: 1, isclocale: 1, isleadbyte: [0; 32] }) };
    out
}

#[unsafe(export_name = "?_Getcoll@_Locinfo@std@@QEBA?AU_Collvec@@XZ")]
pub unsafe extern "C" fn locinfo_getcoll(_this: *const Locinfo, out: *mut Collvec) -> *mut Collvec {
    // SAFETY: caller's sret storage.
    unsafe { out.write(Collvec { page: 0, _pad: 0, locale_name: core::ptr::null_mut() }) };
    out
}

#[unsafe(export_name = "?_Gettnames@_Locinfo@std@@QEBA?AV_Timevec@2@XZ")]
pub unsafe extern "C" fn locinfo_gettnames(_this: *const Locinfo, out: *mut Timevec) -> *mut Timevec {
    // SAFETY: caller's sret storage.
    unsafe { out.write(Timevec { ptr: core::ptr::null_mut() }) };
    out
}

#[unsafe(export_name = "?_W_Gettnames@_Locinfo@std@@QEBA?AV_Timevec@2@XZ")]
pub unsafe extern "C" fn locinfo_w_gettnames(_this: *const Locinfo, out: *mut Timevec) -> *mut Timevec {
    // SAFETY: caller's sret storage.
    unsafe { out.write(Timevec { ptr: core::ptr::null_mut() }) };
    out
}
