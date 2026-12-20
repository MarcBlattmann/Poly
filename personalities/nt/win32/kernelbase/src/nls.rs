//! National-language support basics (Learn's `stringapiset.h` and
//! `winnls.h` pages): the code pages, `MultiByteToWideChar`,
//! `WideCharToMultiByte`, `CompareStringOrdinal`. The conversions and
//! their rules are `poly_kernelbase::nls`'s (ADR 0079, second slice).

use crate::base::*;
use poly_kernelbase::error::*;
use poly_kernelbase::nls;

/// `GetACP`: Windows-1252.
#[unsafe(no_mangle)]
pub extern "system" fn GetACP() -> u32 {
    nls::ANSI_CODE_PAGE
}

/// `GetOEMCP`: 437.
#[unsafe(no_mangle)]
pub extern "system" fn GetOEMCP() -> u32 {
    nls::OEM_CODE_PAGE
}

/// `IsValidCodePage`.
#[unsafe(no_mangle)]
pub extern "system" fn IsValidCodePage(code_page: u32) -> i32 {
    nls::is_valid_code_page(code_page) as i32
}

/// `GetCPInfo`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn GetCPInfo(code_page: u32, info: *mut u8) -> i32 {
    if info.is_null() {
        return fail(ERROR_INVALID_PARAMETER, FALSE);
    }
    match nls::code_page(code_page) {
        Ok(cp) => {
            let b = nls::cp_info(cp);
            // SAFETY: the caller's CPINFO.
            unsafe { core::ptr::copy_nonoverlapping(b.as_ptr(), info, b.len()) };
            TRUE
        }
        Err(e) => fail(e, FALSE),
    }
}

/// `IsDBCSLeadByteEx`: whether `byte` is a lead byte of the code page;
/// `ERROR_INVALID_PARAMETER` for a code page Poly lacks (ADR 0094).
#[unsafe(no_mangle)]
pub extern "system" fn IsDBCSLeadByteEx(code_page: u32, byte: u8) -> i32 {
    match nls::is_lead_byte(code_page, byte) {
        Ok(lead) => lead as i32,
        Err(e) => fail(e, FALSE),
    }
}

/// `IsDBCSLeadByte`: in the ANSI code page (1252: never).
#[unsafe(no_mangle)]
pub extern "system" fn IsDBCSLeadByte(byte: u8) -> i32 {
    IsDBCSLeadByteEx(nls::CP_ACP, byte)
}

/// The input of a conversion: `len` -1 is NUL-terminated, the NUL
/// included in what is converted (Learn); 0 or below -1 is
/// `ERROR_INVALID_PARAMETER`.
///
/// # Safety
/// `p` holds `len` elements, or a NUL-terminated string when `len` is -1.
unsafe fn input<'a, T: Copy + PartialEq + Default>(p: *const T, len: i32) -> Result<&'a [T], u32> {
    if p.is_null() || len == 0 || len < -1 {
        return Err(ERROR_INVALID_PARAMETER);
    }
    let n = if len == -1 {
        let mut n = 0;
        // SAFETY: the caller's NUL-terminated string.
        while unsafe { *p.add(n) } != T::default() {
            n += 1;
        }
        n + 1
    } else {
        len as usize
    };
    // SAFETY: the caller's contract.
    Ok(unsafe { core::slice::from_raw_parts(p, n) })
}

/// `MultiByteToWideChar`: the characters written, or (`cchWideChar` 0)
/// needed; 0 with the error on failure.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn MultiByteToWideChar(
    code_page: u32,
    flags: u32,
    src: *const u8,
    src_len: i32,
    dst: *mut u16,
    dst_len: i32,
) -> i32 {
    if dst_len < 0 || (dst_len > 0 && dst.is_null()) {
        return fail(ERROR_INVALID_PARAMETER, 0);
    }
    // SAFETY: the caller's string.
    let s = match unsafe { input(src, src_len) } {
        Ok(s) => s,
        Err(e) => return fail(e, 0),
    };
    let out = if dst_len == 0 {
        None
    } else {
        // SAFETY: `dst` is non-null and holds `dst_len` `u16` elements per Win32 contract.
        Some(unsafe { core::slice::from_raw_parts_mut(dst, dst_len as usize) })
    };
    match nls::multi_byte_to_wide_into(code_page, flags, s, out) {
        Ok(n) => n as i32,
        Err(e) => fail(e, 0),
    }
}

/// `WideCharToMultiByte`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn WideCharToMultiByte(
    code_page: u32,
    flags: u32,
    src: *const u16,
    src_len: i32,
    dst: *mut u8,
    dst_len: i32,
    default_char: *const u8,
    used_default: *mut i32,
) -> i32 {
    if dst_len < 0 || (dst_len > 0 && dst.is_null()) {
        return fail(ERROR_INVALID_PARAMETER, 0);
    }
    // SAFETY: the caller's string.
    let s = match unsafe { input(src, src_len) } {
        Ok(s) => s,
        Err(e) => return fail(e, 0),
    };
    // SAFETY: optional default character pointer.
    let d = if default_char.is_null() { None } else { Some(unsafe { *default_char }) };
    let out = if dst_len == 0 {
        None
    } else {
        // SAFETY: `dst` is non-null and holds `dst_len` bytes per Win32 contract.
        Some(unsafe { core::slice::from_raw_parts_mut(dst, dst_len as usize) })
    };
    match nls::wide_to_multi_byte_into(code_page, flags, s, out, d, !used_default.is_null()) {
        Ok((n, used)) => {
            if !used_default.is_null() {
                // SAFETY: the caller's out-pointer.
                unsafe { used_default.write(used as i32) };
            }
            n as i32
        }
        Err(e) => fail(e, 0),
    }
}

/// A string argument of a comparison: `len` -1 is NUL-terminated (the NUL
/// not compared).
///
/// # Safety
/// As [`input`].
unsafe fn compared<'a>(p: *const u16, len: i32) -> Result<&'a [u16], u32> {
    if len == -1 {
        // SAFETY: the caller's NUL-terminated string.
        return unsafe { wide_arg(p) }.ok_or(ERROR_INVALID_PARAMETER);
    }
    if len < 0 || (p.is_null() && len > 0) {
        return Err(ERROR_INVALID_PARAMETER);
    }
    if len == 0 {
        return Ok(&[]);
    }
    // SAFETY: the caller's `len` units.
    Ok(unsafe { core::slice::from_raw_parts(p, len as usize) })
}

/// `CompareStringOrdinal`: `CSTR_*`, or 0 with `ERROR_INVALID_PARAMETER`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn CompareStringOrdinal(
    a: *const u16,
    a_len: i32,
    b: *const u16,
    b_len: i32,
    ignore_case: i32,
) -> i32 {
    // SAFETY: the caller's strings.
    match unsafe { (compared(a, a_len), compared(b, b_len)) } {
        (Ok(a), Ok(b)) => nls::compare_ordinal(a, b, ignore_case != 0),
        (Err(e), _) | (_, Err(e)) => fail(e, 0),
    }
}
