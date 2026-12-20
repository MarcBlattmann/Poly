//! libcommonCrypto: `CCRandomGenerateBytes` (`<CommonCrypto/CommonRandom.h>`).

use core::ffi::c_void;

const K_CC_SUCCESS: i32 = 0;
const K_CC_PARAM_ERROR: i32 = -4300;
const K_CC_RNG_FAILURE: i32 = -4308;

/// `CCRandomGenerateBytes(bytes, count)`: fills `count` bytes using Darwin
/// `getentropy` (BSD 500, max 256 bytes per call).
#[unsafe(no_mangle)]
unsafe extern "C" fn CCRandomGenerateBytes(bytes: *mut c_void, count: usize) -> i32 {
    if count == 0 {
        return K_CC_SUCCESS;
    }
    if bytes.is_null() {
        return K_CC_PARAM_ERROR;
    }
    let mut off = 0usize;
    while off < count {
        let chunk = (count - off).min(256);
        let ptr = (bytes as usize + off) as u64;
        if crate::raw3(500, ptr, chunk as u64, 0).is_err() {
            return K_CC_RNG_FAILURE;
        }
        off += chunk;
    }
    K_CC_SUCCESS
}
