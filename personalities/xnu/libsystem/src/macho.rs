//! libmacho: thin Mach-O C ABI wrappers over `poly_libsystem::macho_rt`
//! (`<mach-o/swap.h>`, `<mach-o/getsect.h>`).

use core::ffi::c_char;
use poly_libsystem::macho_rt::{
    self, FatArch, FatHeader, LinkeditDataCommand, LoadCommand, MachHeader, MachHeader64, SegmentCommand,
    SegmentCommand64, SymtabCommand,
};

#[unsafe(no_mangle)]
unsafe extern "C" fn swap_fat_header(header: *mut FatHeader, _target_byte_sex: i32) {
    if !header.is_null() {
        // SAFETY: caller provides a valid mutable `fat_header`.
        unsafe { macho_rt::swap_fat_header(&mut *header) };
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn swap_fat_arch(fat_arch: *mut FatArch, nfat_arch: u32, _target_byte_sex: i32) {
    if fat_arch.is_null() {
        return;
    }
    for i in 0..nfat_arch as usize {
        // SAFETY: caller provides `nfat_arch` entries.
        unsafe { macho_rt::swap_fat_arch(&mut *fat_arch.add(i)) };
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn swap_mach_header(mh: *mut MachHeader, _target_byte_sex: i32) {
    if !mh.is_null() {
        // SAFETY: caller provides a valid mutable `mach_header`.
        unsafe { macho_rt::swap_mach_header(&mut *mh) };
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn swap_mach_header_64(mh: *mut MachHeader64, _target_byte_sex: i32) {
    if !mh.is_null() {
        // SAFETY: caller provides a valid mutable `mach_header_64`.
        unsafe { macho_rt::swap_mach_header_64(&mut *mh) };
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn swap_load_command(lc: *mut LoadCommand, _target_byte_sex: i32) {
    if !lc.is_null() {
        // SAFETY: caller provides a valid mutable `load_command`.
        unsafe { macho_rt::swap_load_command(&mut *lc) };
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn swap_segment_command(sg: *mut SegmentCommand, _target_byte_sex: i32) {
    if !sg.is_null() {
        // SAFETY: caller provides a valid mutable `segment_command`.
        unsafe { macho_rt::swap_segment_command(&mut *sg) };
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn swap_segment_command_64(sg: *mut SegmentCommand64, _target_byte_sex: i32) {
    if !sg.is_null() {
        // SAFETY: caller provides a valid mutable `segment_command_64`.
        unsafe { macho_rt::swap_segment_command_64(&mut *sg) };
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn swap_symtab_command(st: *mut SymtabCommand, _target_byte_sex: i32) {
    if !st.is_null() {
        // SAFETY: caller provides a valid mutable `symtab_command`.
        unsafe { macho_rt::swap_symtab_command(&mut *st) };
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn swap_linkedit_data_command(ldc: *mut LinkeditDataCommand, _target_byte_sex: i32) {
    if !ldc.is_null() {
        // SAFETY: caller provides a valid mutable `linkedit_data_command`.
        unsafe { macho_rt::swap_linkedit_data_command(&mut *ldc) };
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn getsectiondata(
    mhp: *const MachHeader64,
    segname: *const c_char,
    sectname: *const c_char,
    size: *mut usize,
) -> *mut u8 {
    // SAFETY: caller passes a loaded `mach_header_64` and NUL-terminated names.
    unsafe { macho_rt::getsectiondata(mhp, segname as *const u8, sectname as *const u8, size as *mut u64) as *mut u8 }
}
