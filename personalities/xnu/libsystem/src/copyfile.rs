//! libcopyfile: `copyfile(3)` file data copier (`<copyfile.h>`).

use core::ffi::{c_char, c_void};

const COPYFILE_DATA: u32 = 1 << 3;
const O_RDONLY: u64 = 0;
const O_WRONLY_CREAT_TRUNC: u64 = 0x0601;

/// `copyfile(from, to, state, flags)`: copies file contents when `COPYFILE_DATA`
/// (or 0) is requested; returns 0 on success or -1 on error.
#[unsafe(no_mangle)]
unsafe extern "C" fn copyfile(from: *const c_char, to: *const c_char, _state: *mut c_void, flags: u32) -> i32 {
    if from.is_null() || to.is_null() {
        crate::set_errno(poly_libsystem::sys::errno::EINVAL);
        return -1;
    }
    if flags & COPYFILE_DATA == 0 && flags != 0 {
        return 0;
    }
    let src_fd = match crate::raw3(5, from as u64, O_RDONLY, 0) {
        Ok(fd) => fd,
        Err(e) => {
            crate::set_errno(e as i32);
            return -1;
        }
    };
    let dst_fd = match crate::raw3(5, to as u64, O_WRONLY_CREAT_TRUNC, 0o644) {
        Ok(fd) => fd,
        Err(e) => {
            let _ = crate::raw3(6, src_fd, 0, 0);
            crate::set_errno(e as i32);
            return -1;
        }
    };
    let mut buf = [0u8; 4096];
    let mut res = 0i32;
    loop {
        match crate::raw3(3, src_fd, buf.as_mut_ptr() as u64, buf.len() as u64) {
            Ok(0) => break,
            Ok(n) => {
                let mut written = 0u64;
                while written < n {
                    match crate::raw3(4, dst_fd, buf.as_ptr() as u64 + written, n - written) {
                        Ok(w) => written += w,
                        Err(e) => {
                            crate::set_errno(e as i32);
                            res = -1;
                            break;
                        }
                    }
                }
                if res != 0 {
                    break;
                }
            }
            Err(e) => {
                crate::set_errno(e as i32);
                res = -1;
                break;
            }
        }
    }
    let _ = crate::raw3(6, dst_fd, 0, 0);
    let _ = crate::raw3(6, src_fd, 0, 0);
    res
}
