//! libsystem_blocks: Clang Blocks runtime primitives (`<Block.h>` and
//! `<Block_private.h>` ABI).

use core::ffi::c_void;

/// `BLOCK_FIELD_IS_OBJECT` = 3, `BLOCK_FIELD_IS_BLOCK` = 7,
/// `BLOCK_FIELD_IS_BYREF` = 8, `BLOCK_FIELD_IS_WEAK` = 16,
/// `BLOCK_BYREF_CALLER` = 128.
const BLOCK_FIELD_IS_OBJECT: i32 = 3;
const BLOCK_FIELD_IS_BLOCK: i32 = 7;
const BLOCK_FIELD_IS_BYREF: i32 = 8;
const BLOCK_FIELD_IS_WEAK: i32 = 16;
const BLOCK_BYREF_CALLER: i32 = 128;

/// `struct Block_byref` header prefix.
#[repr(C)]
struct BlockByref {
    isa: *mut c_void,
    forwarding: *mut BlockByref,
    flags: i32,
    size: i32,
}

/// Class pointers for stack and global blocks (referenced by Clang codegen).
#[unsafe(no_mangle)]
#[allow(non_upper_case_globals)]
static mut _NSConcreteGlobalBlock: [usize; 32] = [0; 32];

#[unsafe(no_mangle)]
#[allow(non_upper_case_globals)]
static mut _NSConcreteStackBlock: [usize; 32] = [0; 32];

#[unsafe(no_mangle)]
unsafe extern "C" fn _Block_object_assign(dest: *mut c_void, object: *const c_void, flags: i32) {
    if dest.is_null() {
        return;
    }
    let kind = flags & !(BLOCK_BYREF_CALLER | BLOCK_FIELD_IS_WEAK);
    if flags & BLOCK_BYREF_CALLER != 0 {
        return;
    }
    // SAFETY: caller provides valid destination slot and object/byref pointer.
    unsafe {
        match kind {
            BLOCK_FIELD_IS_OBJECT | BLOCK_FIELD_IS_BLOCK => {
                *(dest as *mut *const c_void) = object;
            }
            BLOCK_FIELD_IS_BYREF => {
                if !object.is_null() {
                    let src = (*(object as *const BlockByref)).forwarding;
                    *(dest as *mut *mut BlockByref) = src;
                } else {
                    *(dest as *mut *const c_void) = core::ptr::null();
                }
            }
            _ => {
                *(dest as *mut *const c_void) = object;
            }
        }
    }
}

#[unsafe(no_mangle)]
extern "C" fn _Block_object_dispose(_object: *const c_void, _flags: i32) {}
