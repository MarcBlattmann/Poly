//! More of the Automation types (ADR 0220, B2b): arrays of several dimensions
//! (`SafeArrayCreate`), copying arrays (`SafeArrayCopy`), `VariantCopyInd` and the conversions of
//! `VariantChangeType` the marshaller and `ITypeInfo::Invoke` need (numbers, booleans, strings).
//! Learn: "SafeArrayCreate", "SafeArrayCopy", "VariantCopyInd", "VariantChangeType".

use crate::com::*;
use crate::{
    GetProcessHeap, HeapAlloc, HeapFree, SysAllocStringLen, SysFreeString, SysStringLen, VariantClear, VariantCopy,
    VariantInit,
};
use alloc::string::String;
use alloc::vec::Vec;
use poly_com::typelib::*;
use poly_kernelbase::oleaut::{VARIANT_SIZE, VARIANT_VALUE, VT_ARRAY, VT_BYREF};
use poly_kernelbase::safearray::{self as sa, Element};

pub(crate) const DISP_E_TYPEMISMATCH: Hresult = 0x8002_0005_u32 as i32;
pub(crate) const DISP_E_OVERFLOW: Hresult = 0x8002_000A_u32 as i32;
pub(crate) const DISP_E_BADVARTYPE: Hresult = 0x8002_0008_u32 as i32;

/// A `VARIANT` as bytes (24 on x64).
pub(crate) type Variant = [u8; VARIANT_SIZE];

pub(crate) fn vt_of(v: *const u8) -> u16 {
    // SAFETY: the caller's VARIANT.
    unsafe { v.cast::<u16>().read_unaligned() }
}

pub(crate) fn value_of(v: *const u8) -> u64 {
    // SAFETY: the caller's VARIANT: 8 bytes of value at offset 8.
    unsafe { v.add(VARIANT_VALUE).cast::<u64>().read_unaligned() }
}

pub(crate) fn set(v: *mut u8, vt: u16, value: u64) {
    // SAFETY: the caller's VARIANT.
    unsafe {
        core::ptr::write_bytes(v, 0, VARIANT_SIZE);
        v.cast::<u16>().write_unaligned(vt);
        v.add(VARIANT_VALUE).cast::<u64>().write_unaligned(value);
    }
}

// ----- arrays --------------------------------------------------------------------------------------

/// `SafeArrayCreate(vt, cDims, rgsabound)`: an array of zeroed elements; the bounds are kept in
/// the order given (dimension 1 first, as `SafeArrayGetLBound` reads them).
#[unsafe(no_mangle)]
pub unsafe extern "system" fn SafeArrayCreate(vt: u16, dims: u32, bounds: *const [u32; 2]) -> *mut u8 {
    if dims == 0 || bounds.is_null() || dims > 64 {
        return core::ptr::null_mut();
    }
    // SAFETY: the caller's `dims` bounds.
    let b: Vec<(u32, i32)> = (0..dims as usize)
        .map(|i| unsafe {
            let x = *bounds.add(i);
            (x[0], x[1] as i32)
        })
        .collect();
    create(vt, &b)
}

/// An array of type `vt` with the bounds `(cElements, lLbound)` per dimension (NULL on failure).
pub(crate) fn create(vt: u16, bounds: &[(u32, i32)]) -> *mut u8 {
    let Some((size, _)) = sa::element(vt) else { return core::ptr::null_mut() };
    let count: u64 = bounds.iter().map(|b| u64::from(b.0)).product();
    let Some(bytes) = u32::try_from(count).ok().and_then(|c| sa::data_size(size, c)) else {
        return core::ptr::null_mut();
    };
    // SAFETY: the process heap, zeroed; the descriptor is written in full below.
    unsafe {
        let block = HeapAlloc(GetProcessHeap(), 8, sa::SA_HIDDEN + sa::SA_BOUNDS + 8 * bounds.len());
        let data = HeapAlloc(GetProcessHeap(), 8, bytes.max(1));
        if block.is_null() || data.is_null() {
            HeapFree(GetProcessHeap(), 0, block);
            HeapFree(GetProcessHeap(), 0, data);
            return core::ptr::null_mut();
        }
        block.cast::<u32>().write(u32::from(vt));
        let psa = block.add(sa::SA_HIDDEN);
        psa.add(sa::SA_DIMS).cast::<u16>().write(bounds.len() as u16);
        psa.add(sa::SA_FEATURES).cast::<u16>().write(sa::features(vt));
        psa.add(sa::SA_ELEMENT_SIZE).cast::<u32>().write(size);
        psa.add(sa::SA_DATA).cast::<*mut u8>().write(data);
        for (i, (n, lo)) in bounds.iter().enumerate() {
            psa.add(sa::SA_BOUNDS + 8 * i).cast::<u32>().write(*n);
            psa.add(sa::SA_BOUNDS + 8 * i + 4).cast::<i32>().write(*lo);
        }
        psa
    }
}

/// What an array is: its element type, bounds, element size and data.
pub(crate) struct ArrayInfo {
    pub vt: u16,
    pub bounds: Vec<(u32, i32)>,
    pub size: u32,
    pub data: *mut u8,
}

impl ArrayInfo {
    pub(crate) fn count(&self) -> usize {
        if self.bounds.is_empty() { 0 } else { self.bounds.iter().map(|b| b.0 as usize).product() }
    }
}

/// Read an array's descriptor.
///
/// # Safety
/// `psa` is a `SAFEARRAY`.
pub(crate) unsafe fn info(psa: *const u8) -> Option<ArrayInfo> {
    if psa.is_null() {
        return None;
    }
    let mut vt = 0u16;
    // SAFETY: the caller's descriptor.
    if unsafe { crate::SafeArrayGetVartype(psa, &mut vt) } != 0 {
        return None;
    }
    // SAFETY: as above.
    unsafe {
        let dims = psa.add(sa::SA_DIMS).cast::<u16>().read_unaligned() as usize;
        let bounds = (0..dims)
            .map(|d| {
                (
                    psa.add(sa::SA_BOUNDS + 8 * d).cast::<u32>().read_unaligned(),
                    psa.add(sa::SA_BOUNDS + 8 * d + 4).cast::<i32>().read_unaligned(),
                )
            })
            .collect();
        Some(ArrayInfo {
            vt,
            bounds,
            size: psa.add(sa::SA_ELEMENT_SIZE).cast::<u32>().read_unaligned(),
            data: psa.add(sa::SA_DATA).cast::<*mut u8>().read_unaligned(),
        })
    }
}

/// `SafeArrayCopy(psa, ppsaOut)`: a new array with copies of the elements.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn SafeArrayCopy(psa: *const u8, out: *mut *mut u8) -> Hresult {
    if out.is_null() {
        return E_INVALIDARG;
    }
    put(out, core::ptr::null_mut());
    if psa.is_null() {
        return S_OK;
    }
    // SAFETY: the caller's descriptor.
    let Some(a) = (unsafe { info(psa) }) else { return E_INVALIDARG };
    let n = create(a.vt, &a.bounds);
    if n.is_null() {
        return E_OUTOFMEMORY;
    }
    // SAFETY: the new array's descriptor (same shape).
    let b = unsafe { info(n) }.unwrap_or_else(|| unreachable!());
    let kind = sa::element(a.vt).map_or(Element::Bits, |e| e.1);
    let count = a.count();
    if count > 0 && (a.data.is_null() || b.data.is_null()) {
        // SAFETY: `n` is our newly created array.
        unsafe { crate::SafeArrayDestroy(n) };
        return E_INVALIDARG;
    }
    for i in 0..count {
        // SAFETY: element `i` of both arrays.
        unsafe {
            let s = a.data.add(i * a.size as usize);
            let d = b.data.add(i * b.size as usize);
            match kind {
                Element::Bits => core::ptr::copy_nonoverlapping(s, d, a.size as usize),
                Element::Bstr => {
                    let x = s.cast::<*mut u16>().read_unaligned();
                    let c = if x.is_null() {
                        x
                    } else {
                        let dup = SysAllocStringLen(x, SysStringLen(x));
                        if dup.is_null() {
                            crate::SafeArrayDestroy(n);
                            return E_OUTOFMEMORY;
                        }
                        dup
                    };
                    d.cast::<*mut u16>().write_unaligned(c);
                }
                Element::Interface => {
                    let x = s.cast::<*mut core::ffi::c_void>().read_unaligned();
                    add_ref(x);
                    d.cast::<*mut core::ffi::c_void>().write_unaligned(x);
                }
                Element::Variant => {
                    let hr = VariantCopy(d, s);
                    if hr != 0 {
                        crate::SafeArrayDestroy(n);
                        return hr as Hresult;
                    }
                }
            }
        }
    }
    put(out, n);
    S_OK
}

// ----- variants ------------------------------------------------------------------------------------

/// `VariantCopyInd(dest, src)`: like `VariantCopy`, but a by-reference variant is copied as the
/// value it points to.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn VariantCopyInd(dest: *mut u8, src: *const u8) -> Hresult {
    if dest.is_null() || src.is_null() {
        return E_INVALIDARG;
    }
    let vt = vt_of(src);
    if vt & VT_BYREF == 0 {
        // SAFETY: the caller's variants.
        return unsafe { copy(dest, src) };
    }
    let base = vt & !VT_BYREF;
    let p = value_of(src) as *const u8;
    if p.is_null() {
        return E_INVALIDARG;
    }
    let mut tmp: Variant = [0; VARIANT_SIZE];
    if base == VT_VARIANT {
        // SAFETY: a pointer to a VARIANT.
        return unsafe { VariantCopyInd(dest, p) };
    }
    // SAFETY: a pointer to a value of `base`.
    let bits = unsafe {
        match base & !VT_ARRAY {
            _ if base & VT_ARRAY != 0 => p.cast::<u64>().read_unaligned(),
            VT_I1 | VT_UI1 => u64::from(p.read()),
            VT_I2 | VT_UI2 | VT_BOOL => u64::from(p.cast::<u16>().read_unaligned()),
            VT_I4 | VT_UI4 | VT_R4 | VT_ERROR | VT_INT | VT_UINT => u64::from(p.cast::<u32>().read_unaligned()),
            VT_DECIMAL => return E_NOTIMPL,
            _ => p.cast::<u64>().read_unaligned(),
        }
    };
    set(tmp.as_mut_ptr(), base, bits);
    // SAFETY: `tmp` borrows what it points to; `copy` duplicates it.
    unsafe { copy(dest, tmp.as_ptr()) }
}

/// `VariantCopy` that also copies arrays.
///
/// # Safety
/// The caller's variants.
pub(crate) unsafe fn copy(dest: *mut u8, src: *const u8) -> Hresult {
    let vt = vt_of(src);
    if vt & VT_ARRAY != 0 && vt & VT_BYREF == 0 {
        if core::ptr::eq(dest, src) {
            return S_OK;
        }
        let mut n: *mut u8 = core::ptr::null_mut();
        // SAFETY: the array the variant holds.
        let hr = unsafe { SafeArrayCopy(value_of(src) as *const u8, &mut n) };
        if hr < 0 {
            return hr;
        }
        // SAFETY: the caller's destination.
        unsafe { VariantClear(dest) };
        set(dest, vt, n as u64);
        return S_OK;
    }
    // SAFETY: the caller's variants.
    unsafe { VariantCopy(dest, src) as Hresult }
}

/// Convert `src` to type `to` into `dest` (a fresh variant), delegating numeric/bool/BSTR
/// conversions to the host-tested `poly_kernelbase::oleaut` helpers.
///
/// # Safety
/// `src` and `dest` are variants.
pub(crate) unsafe fn change_type(dest: *mut u8, src: *const u8, to: u16) -> Hresult {
    use poly_kernelbase::oleaut as oa;
    let mut vt = vt_of(src);
    let mut bits = value_of(src);
    let mut deref: Variant = [0; VARIANT_SIZE];
    if vt & VT_BYREF != 0 {
        // SAFETY: the caller's variant; `deref` holds the value it points to.
        let hr = unsafe { VariantCopyInd(deref.as_mut_ptr(), src) };
        if hr < 0 {
            return hr;
        }
        vt = vt_of(deref.as_ptr());
        bits = value_of(deref.as_ptr());
    }
    let src_v = if vt_of(deref.as_ptr()) != 0 { deref.as_ptr() } else { src };
    let r = if vt == to || to == VT_VARIANT {
        // SAFETY: the variants.
        unsafe { copy(dest, src_v) }
    } else if to == VT_BSTR {
        let text = if vt == VT_EMPTY { Some(String::new()) } else { oa::var_number_text(vt, bits) };
        match text {
            Some(t) => {
                let s = bstr(&t);
                if s.is_null() {
                    E_OUTOFMEMORY
                } else {
                    set(dest, VT_BSTR, s as u64);
                    S_OK
                }
            }
            None => DISP_E_TYPEMISMATCH,
        }
    } else if vt == VT_BSTR {
        // SAFETY: the BSTR the variant holds.
        let s = unsafe { bstr_text(bits as *const u16) }.unwrap_or_default();
        match oa::parse_bstr_to_number(&s, to) {
            Ok(b) => {
                set(dest, to, b);
                S_OK
            }
            Err(hr) => hr as Hresult,
        }
    } else if to == VT_EMPTY {
        set(dest, VT_EMPTY, 0);
        S_OK
    } else {
        match oa::var_number(vt, bits) {
            Some((f, i)) => match oa::to_var_number(to, f, i) {
                Ok(b) => {
                    set(dest, to, b);
                    S_OK
                }
                Err(hr) => hr as Hresult,
            },
            None => DISP_E_TYPEMISMATCH,
        }
    };
    if vt_of(deref.as_ptr()) != 0 {
        // SAFETY: our copy.
        unsafe { VariantClear(deref.as_mut_ptr()) };
    }
    r
}

/// `VariantChangeType(dest, src, flags, vt)`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn VariantChangeType(dest: *mut u8, src: *const u8, _flags: u16, vt: u16) -> Hresult {
    if dest.is_null() || src.is_null() {
        return E_INVALIDARG;
    }
    let mut tmp: Variant = [0; VARIANT_SIZE];
    // SAFETY: the caller's variants; the result goes through `tmp` (dest may be src).
    unsafe {
        VariantInit(tmp.as_mut_ptr());
        let hr = change_type(tmp.as_mut_ptr(), src, vt);
        if hr < 0 {
            return hr;
        }
        VariantClear(dest);
        core::ptr::copy_nonoverlapping(tmp.as_ptr(), dest, VARIANT_SIZE);
    }
    S_OK
}

/// `VariantChangeTypeEx(dest, src, lcid, flags, vt)`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn VariantChangeTypeEx(
    dest: *mut u8,
    src: *const u8,
    _lcid: u32,
    flags: u16,
    vt: u16,
) -> Hresult {
    // SAFETY: as above.
    unsafe { VariantChangeType(dest, src, flags, vt) }
}

/// Free what a BSTR-holding slot owns (used by the marshaller's temporaries).
pub(crate) fn free_bstr(b: *mut u16) {
    // SAFETY: a BSTR or NULL.
    unsafe { SysFreeString(b) };
}
