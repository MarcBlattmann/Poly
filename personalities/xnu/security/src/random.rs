//! `SecRandomCopyBytes` backed by `getentropy` + [`poly_mac_security::SecRng`].

use core::ffi::c_void;
use poly_mac_security::SecRng;
use poly_mac_security::error::{ERR_SEC_NOT_AVAILABLE, ERR_SEC_PARAM, ERR_SEC_SUCCESS};

unsafe extern "C" {
    fn getentropy(buf: *mut u8, buflen: usize) -> i32;
}

/// Seed a fresh [`SecRng`] from `getentropy`, returning `None` if the OS
/// entropy source fails.
pub fn seeded_rng() -> Option<SecRng> {
    let mut seed = [0u8; 32];
    // SAFETY: `seed` is valid writable 32-byte stack storage.
    let rc = unsafe { getentropy(seed.as_mut_ptr(), seed.len()) };
    if rc != 0 {
        return None;
    }
    Some(SecRng::from_seed(&seed))
}

#[unsafe(no_mangle)]
pub extern "C" fn SecRandomCopyBytes(_rnd: *const c_void, count: usize, bytes: *mut u8) -> i32 {
    if bytes.is_null() {
        return ERR_SEC_PARAM;
    }
    if count == 0 {
        return ERR_SEC_SUCCESS;
    }
    let Some(mut rng) = seeded_rng() else {
        return ERR_SEC_NOT_AVAILABLE;
    };
    // SAFETY: Caller guarantees `bytes` points to `count` writable bytes.
    let out = unsafe { core::slice::from_raw_parts_mut(bytes, count) };
    rng.fill_bytes(out);
    ERR_SEC_SUCCESS
}
