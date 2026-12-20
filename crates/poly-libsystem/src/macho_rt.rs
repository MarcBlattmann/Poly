//! Clean-room Mach-O byte-swapping helpers (`<mach-o/swap.h>`) and
//! `getsectiondata` over mapped 64-bit Mach-O images.

use core::mem::size_of;

pub const MH_MAGIC: u32 = 0xfeed_face;
pub const MH_CIGAM: u32 = 0xcefa_edfe;
pub const MH_MAGIC_64: u32 = 0xfeed_facf;
pub const MH_CIGAM_64: u32 = 0xcffa_edfe;

pub const FAT_MAGIC: u32 = 0xcafe_babe;
pub const FAT_CIGAM: u32 = 0xbeba_feca;

pub const LC_SEGMENT: u32 = 0x1;
pub const LC_SYMTAB: u32 = 0x2;
pub const LC_SEGMENT_64: u32 = 0x19;

/// Universal binary header (`struct fat_header`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FatHeader {
    pub magic: u32,
    pub nfat_arch: u32,
}

/// Universal binary slice descriptor (`struct fat_arch`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FatArch {
    pub cputype: i32,
    pub cpusubtype: i32,
    pub offset: u32,
    pub size: u32,
    pub align: u32,
}

/// 32-bit Mach-O header (`struct mach_header`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MachHeader {
    pub magic: u32,
    pub cputype: i32,
    pub cpusubtype: i32,
    pub filetype: u32,
    pub ncmds: u32,
    pub sizeofcmds: u32,
    pub flags: u32,
}

/// 64-bit Mach-O header (`struct mach_header_64`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MachHeader64 {
    pub magic: u32,
    pub cputype: i32,
    pub cpusubtype: i32,
    pub filetype: u32,
    pub ncmds: u32,
    pub sizeofcmds: u32,
    pub flags: u32,
    pub reserved: u32,
}

/// Mach-O load command prefix (`struct load_command`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LoadCommand {
    pub cmd: u32,
    pub cmdsize: u32,
}

/// 32-bit segment load command (`struct segment_command`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SegmentCommand {
    pub cmd: u32,
    pub cmdsize: u32,
    pub segname: [u8; 16],
    pub vmaddr: u32,
    pub vmsize: u32,
    pub fileoff: u32,
    pub filesize: u32,
    pub maxprot: i32,
    pub initprot: i32,
    pub nsects: u32,
    pub flags: u32,
}

/// 64-bit segment load command (`struct segment_command_64`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SegmentCommand64 {
    pub cmd: u32,
    pub cmdsize: u32,
    pub segname: [u8; 16],
    pub vmaddr: u64,
    pub vmsize: u64,
    pub fileoff: u64,
    pub filesize: u64,
    pub maxprot: i32,
    pub initprot: i32,
    pub nsects: u32,
    pub flags: u32,
}

/// 64-bit section descriptor (`struct section_64`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Section64 {
    pub sectname: [u8; 16],
    pub segname: [u8; 16],
    pub addr: u64,
    pub size: u64,
    pub offset: u32,
    pub align: u32,
    pub reloff: u32,
    pub nreloc: u32,
    pub flags: u32,
    pub reserved1: u32,
    pub reserved2: u32,
    pub reserved3: u32,
}

/// Symbol table load command (`struct symtab_command`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SymtabCommand {
    pub cmd: u32,
    pub cmdsize: u32,
    pub symoff: u32,
    pub nsyms: u32,
    pub stroff: u32,
    pub strsize: u32,
}

/// `__LINKEDIT` data load command (`struct linkedit_data_command`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LinkeditDataCommand {
    pub cmd: u32,
    pub cmdsize: u32,
    pub dataoff: u32,
    pub datasize: u32,
}

pub fn swap_fat_header(header: &mut FatHeader) {
    header.magic = header.magic.swap_bytes();
    header.nfat_arch = header.nfat_arch.swap_bytes();
}

pub fn swap_fat_arch(fat_arch: &mut FatArch) {
    fat_arch.cputype = fat_arch.cputype.swap_bytes();
    fat_arch.cpusubtype = fat_arch.cpusubtype.swap_bytes();
    fat_arch.offset = fat_arch.offset.swap_bytes();
    fat_arch.size = fat_arch.size.swap_bytes();
    fat_arch.align = fat_arch.align.swap_bytes();
}

pub fn swap_mach_header(mh: &mut MachHeader) {
    mh.magic = mh.magic.swap_bytes();
    mh.cputype = mh.cputype.swap_bytes();
    mh.cpusubtype = mh.cpusubtype.swap_bytes();
    mh.filetype = mh.filetype.swap_bytes();
    mh.ncmds = mh.ncmds.swap_bytes();
    mh.sizeofcmds = mh.sizeofcmds.swap_bytes();
    mh.flags = mh.flags.swap_bytes();
}

pub fn swap_mach_header_64(mh: &mut MachHeader64) {
    mh.magic = mh.magic.swap_bytes();
    mh.cputype = mh.cputype.swap_bytes();
    mh.cpusubtype = mh.cpusubtype.swap_bytes();
    mh.filetype = mh.filetype.swap_bytes();
    mh.ncmds = mh.ncmds.swap_bytes();
    mh.sizeofcmds = mh.sizeofcmds.swap_bytes();
    mh.flags = mh.flags.swap_bytes();
    mh.reserved = mh.reserved.swap_bytes();
}

pub fn swap_load_command(lc: &mut LoadCommand) {
    lc.cmd = lc.cmd.swap_bytes();
    lc.cmdsize = lc.cmdsize.swap_bytes();
}

pub fn swap_segment_command(sg: &mut SegmentCommand) {
    sg.cmd = sg.cmd.swap_bytes();
    sg.cmdsize = sg.cmdsize.swap_bytes();
    sg.vmaddr = sg.vmaddr.swap_bytes();
    sg.vmsize = sg.vmsize.swap_bytes();
    sg.fileoff = sg.fileoff.swap_bytes();
    sg.filesize = sg.filesize.swap_bytes();
    sg.maxprot = sg.maxprot.swap_bytes();
    sg.initprot = sg.initprot.swap_bytes();
    sg.nsects = sg.nsects.swap_bytes();
    sg.flags = sg.flags.swap_bytes();
}

pub fn swap_segment_command_64(sg: &mut SegmentCommand64) {
    sg.cmd = sg.cmd.swap_bytes();
    sg.cmdsize = sg.cmdsize.swap_bytes();
    sg.vmaddr = sg.vmaddr.swap_bytes();
    sg.vmsize = sg.vmsize.swap_bytes();
    sg.fileoff = sg.fileoff.swap_bytes();
    sg.filesize = sg.filesize.swap_bytes();
    sg.maxprot = sg.maxprot.swap_bytes();
    sg.initprot = sg.initprot.swap_bytes();
    sg.nsects = sg.nsects.swap_bytes();
    sg.flags = sg.flags.swap_bytes();
}

pub fn swap_symtab_command(st: &mut SymtabCommand) {
    st.cmd = st.cmd.swap_bytes();
    st.cmdsize = st.cmdsize.swap_bytes();
    st.symoff = st.symoff.swap_bytes();
    st.nsyms = st.nsyms.swap_bytes();
    st.stroff = st.stroff.swap_bytes();
    st.strsize = st.strsize.swap_bytes();
}

pub fn swap_linkedit_data_command(ldc: &mut LinkeditDataCommand) {
    ldc.cmd = ldc.cmd.swap_bytes();
    ldc.cmdsize = ldc.cmdsize.swap_bytes();
    ldc.dataoff = ldc.dataoff.swap_bytes();
    ldc.datasize = ldc.datasize.swap_bytes();
}

/// Compares a 16-byte NUL-padded Mach-O name field with a NUL-terminated C string.
///
/// # Safety
/// `cstr` must be a valid NUL-terminated C string.
unsafe fn name16_eq_cstr(field: &[u8; 16], cstr: *const u8) -> bool {
    for (i, &fb) in field.iter().enumerate() {
        // SAFETY: caller guarantees `cstr` is NUL-terminated and we stop on 0.
        let cb = unsafe { *cstr.add(i) };
        if fb != cb {
            return false;
        }
        if cb == 0 {
            return true;
        }
    }
    // If all 16 bytes matched without NUL, the C string must end at byte 16.
    // SAFETY: caller guarantees `cstr` is NUL-terminated; previous bytes were non-NUL.
    unsafe { *cstr.add(16) == 0 }
}

/// Walks `LC_SEGMENT_64` and `section_64` entries in a mapped 64-bit Mach-O
/// image, returning the runtime address of the requested section adjusted by
/// the `__TEXT` slide (`(mhp as usize).wrapping_sub(text_vmaddr as usize)`).
///
/// # Safety
/// If non-null, `mhp` must point to a valid mapped `MachHeader64` followed by
/// `mhp.sizeofcmds` readable bytes of load commands. If non-null, `segname`
/// and `sectname` must be valid NUL-terminated C strings. If non-null,
/// `size_out` must be writable and properly aligned.
pub unsafe fn getsectiondata(
    mhp: *const MachHeader64,
    segname: *const u8,
    sectname: *const u8,
    size_out: *mut u64,
) -> *const u8 {
    if !size_out.is_null() {
        // SAFETY: caller guarantees `size_out` is writable and aligned.
        unsafe { *size_out = 0 };
    }
    if mhp.is_null() || segname.is_null() || sectname.is_null() {
        return core::ptr::null();
    }

    // SAFETY: caller guarantees `mhp` points to a readable `MachHeader64`.
    let mh = unsafe { mhp.read_unaligned() };
    if mh.magic != MH_MAGIC_64 {
        return core::ptr::null();
    }

    // SAFETY: caller guarantees `sizeofcmds` bytes follow the header.
    let cmds_base = unsafe { (mhp as *const u8).add(size_of::<MachHeader64>()) };
    let cmds_len = mh.sizeofcmds as usize;

    // Pass 1: find __TEXT vmaddr to compute ASLR slide.
    let mut slide: usize = 0;
    let mut off: usize = 0;
    for _ in 0..mh.ncmds {
        if off.saturating_add(size_of::<LoadCommand>()) > cmds_len {
            return core::ptr::null();
        }
        // SAFETY: bounds checked above against `cmds_len`.
        let lc = unsafe { (cmds_base.add(off) as *const LoadCommand).read_unaligned() };
        let cmdsize = lc.cmdsize as usize;
        if cmdsize < size_of::<LoadCommand>() || off.saturating_add(cmdsize) > cmds_len {
            return core::ptr::null();
        }
        if lc.cmd == LC_SEGMENT_64 && cmdsize >= size_of::<SegmentCommand64>() {
            // SAFETY: bounds checked above against `cmdsize` and `cmds_len`.
            let seg = unsafe { (cmds_base.add(off) as *const SegmentCommand64).read_unaligned() };
            if seg.segname[..7] == *b"__TEXT\0" {
                slide = (mhp as usize).wrapping_sub(seg.vmaddr as usize);
                break;
            }
        }
        off += cmdsize;
    }

    // Pass 2: locate matching segment and section.
    let mut off: usize = 0;
    for _ in 0..mh.ncmds {
        if off.saturating_add(size_of::<LoadCommand>()) > cmds_len {
            return core::ptr::null();
        }
        // SAFETY: bounds checked above against `cmds_len`.
        let lc = unsafe { (cmds_base.add(off) as *const LoadCommand).read_unaligned() };
        let cmdsize = lc.cmdsize as usize;
        if cmdsize < size_of::<LoadCommand>() || off.saturating_add(cmdsize) > cmds_len {
            return core::ptr::null();
        }
        if lc.cmd == LC_SEGMENT_64 && cmdsize >= size_of::<SegmentCommand64>() {
            // SAFETY: bounds checked above against `cmdsize` and `cmds_len`.
            let seg = unsafe { (cmds_base.add(off) as *const SegmentCommand64).read_unaligned() };
            // SAFETY: caller guarantees `segname` is a NUL-terminated C string.
            if unsafe { name16_eq_cstr(&seg.segname, segname) } {
                let sects_size = (seg.nsects as usize).saturating_mul(size_of::<Section64>());
                if size_of::<SegmentCommand64>().saturating_add(sects_size) <= cmdsize {
                    let sects_base = off + size_of::<SegmentCommand64>();
                    for i in 0..seg.nsects as usize {
                        let s_off = sects_base + i * size_of::<Section64>();
                        // SAFETY: bounds checked above against `cmdsize` and `cmds_len`.
                        let sect = unsafe { (cmds_base.add(s_off) as *const Section64).read_unaligned() };
                        // SAFETY: caller guarantees `sectname` is a NUL-terminated C string.
                        if unsafe { name16_eq_cstr(&sect.sectname, sectname) } {
                            if !size_out.is_null() {
                                // SAFETY: caller guarantees `size_out` is writable and aligned.
                                unsafe { *size_out = sect.size };
                            }
                            return sect.addr.wrapping_add(slide as u64) as usize as *const u8;
                        }
                    }
                }
            }
        }
        off += cmdsize;
    }

    core::ptr::null()
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec::Vec;

    #[test]
    fn struct_sizes() {
        assert_eq!(size_of::<FatHeader>(), 8);
        assert_eq!(size_of::<FatArch>(), 20);
        assert_eq!(size_of::<MachHeader>(), 28);
        assert_eq!(size_of::<MachHeader64>(), 32);
        assert_eq!(size_of::<LoadCommand>(), 8);
        assert_eq!(size_of::<SegmentCommand>(), 56);
        assert_eq!(size_of::<SegmentCommand64>(), 72);
        assert_eq!(size_of::<Section64>(), 80);
        assert_eq!(size_of::<SymtabCommand>(), 24);
        assert_eq!(size_of::<LinkeditDataCommand>(), 16);
    }

    #[test]
    fn swap_round_trips() {
        let mut fh = FatHeader { magic: FAT_MAGIC, nfat_arch: 2 };
        let orig_fh = fh;
        swap_fat_header(&mut fh);
        assert_eq!(fh.magic, FAT_CIGAM);
        swap_fat_header(&mut fh);
        assert_eq!(fh, orig_fh);

        let mut fa = FatArch { cputype: 0x0100_0007, cpusubtype: 3, offset: 0x1000, size: 0x2000, align: 12 };
        let orig_fa = fa;
        swap_fat_arch(&mut fa);
        assert_ne!(fa, orig_fa);
        swap_fat_arch(&mut fa);
        assert_eq!(fa, orig_fa);

        let mut mh = MachHeader {
            magic: MH_MAGIC,
            cputype: 7,
            cpusubtype: 3,
            filetype: 2,
            ncmds: 4,
            sizeofcmds: 128,
            flags: 0x85,
        };
        let orig_mh = mh;
        swap_mach_header(&mut mh);
        assert_eq!(mh.magic, MH_CIGAM);
        swap_mach_header(&mut mh);
        assert_eq!(mh, orig_mh);

        let mut mh64 = MachHeader64 {
            magic: MH_MAGIC_64,
            cputype: 0x0100_0007,
            cpusubtype: 3,
            filetype: 2,
            ncmds: 1,
            sizeofcmds: 72,
            flags: 0x0020_0085,
            reserved: 0,
        };
        let orig_mh64 = mh64;
        swap_mach_header_64(&mut mh64);
        assert_eq!(mh64.magic, MH_CIGAM_64);
        swap_mach_header_64(&mut mh64);
        assert_eq!(mh64, orig_mh64);

        let mut lc = LoadCommand { cmd: LC_SEGMENT_64, cmdsize: 72 };
        let orig_lc = lc;
        swap_load_command(&mut lc);
        swap_load_command(&mut lc);
        assert_eq!(lc, orig_lc);

        let mut sg = SegmentCommand {
            cmd: LC_SEGMENT,
            cmdsize: 56,
            segname: *b"__TEXT\0\0\0\0\0\0\0\0\0\0",
            vmaddr: 0x1000,
            vmsize: 0x2000,
            fileoff: 0,
            filesize: 0x2000,
            maxprot: 7,
            initprot: 5,
            nsects: 0,
            flags: 0,
        };
        let orig_sg = sg;
        swap_segment_command(&mut sg);
        assert_eq!(sg.segname, orig_sg.segname);
        swap_segment_command(&mut sg);
        assert_eq!(sg, orig_sg);

        let mut sg64 = SegmentCommand64 {
            cmd: LC_SEGMENT_64,
            cmdsize: 72,
            segname: *b"__TEXT\0\0\0\0\0\0\0\0\0\0",
            vmaddr: 0x1_0000_0000,
            vmsize: 0x4000,
            fileoff: 0,
            filesize: 0x4000,
            maxprot: 7,
            initprot: 5,
            nsects: 1,
            flags: 0,
        };
        let orig_sg64 = sg64;
        swap_segment_command_64(&mut sg64);
        assert_eq!(sg64.segname, orig_sg64.segname);
        swap_segment_command_64(&mut sg64);
        assert_eq!(sg64, orig_sg64);

        let mut st =
            SymtabCommand { cmd: LC_SYMTAB, cmdsize: 24, symoff: 0x4000, nsyms: 10, stroff: 0x4100, strsize: 256 };
        let orig_st = st;
        swap_symtab_command(&mut st);
        swap_symtab_command(&mut st);
        assert_eq!(st, orig_st);

        let mut ldc = LinkeditDataCommand { cmd: 0x1d, cmdsize: 16, dataoff: 0x5000, datasize: 128 };
        let orig_ldc = ldc;
        swap_linkedit_data_command(&mut ldc);
        swap_linkedit_data_command(&mut ldc);
        assert_eq!(ldc, orig_ldc);
    }

    fn push_bytes<T: Copy>(out: &mut Vec<u8>, val: &T) {
        let p = val as *const T as *const u8;
        // SAFETY: `val` is a valid `T` reference; reading its representation as bytes is valid.
        let slice = unsafe { core::slice::from_raw_parts(p, size_of::<T>()) };
        out.extend_from_slice(slice);
    }

    #[test]
    fn getsectiondata_finds_section_with_slide() {
        let text_vmaddr: u64 = 0x1_0000_0000;
        let sect_vmaddr: u64 = text_vmaddr + 0x200;
        let sect_size: u64 = 0x40;

        let seg_cmd_size = (size_of::<SegmentCommand64>() + size_of::<Section64>()) as u32;
        let mh = MachHeader64 {
            magic: MH_MAGIC_64,
            cputype: 0x0100_0007,
            cpusubtype: 3,
            filetype: 2,
            ncmds: 1,
            sizeofcmds: seg_cmd_size,
            flags: 0,
            reserved: 0,
        };
        let seg = SegmentCommand64 {
            cmd: LC_SEGMENT_64,
            cmdsize: seg_cmd_size,
            segname: *b"__TEXT\0\0\0\0\0\0\0\0\0\0",
            vmaddr: text_vmaddr,
            vmsize: 0x1000,
            fileoff: 0,
            filesize: 0x1000,
            maxprot: 7,
            initprot: 5,
            nsects: 1,
            flags: 0,
        };
        let sect = Section64 {
            sectname: *b"__cstring\0\0\0\0\0\0\0",
            segname: *b"__TEXT\0\0\0\0\0\0\0\0\0\0",
            addr: sect_vmaddr,
            size: sect_size,
            offset: 0x200,
            align: 0,
            reloff: 0,
            nreloc: 0,
            flags: 0,
            reserved1: 0,
            reserved2: 0,
            reserved3: 0,
        };

        let mut buf = Vec::new();
        push_bytes(&mut buf, &mh);
        push_bytes(&mut buf, &seg);
        push_bytes(&mut buf, &sect);

        let mhp = buf.as_ptr() as *const MachHeader64;
        let expected_slide = (mhp as usize).wrapping_sub(text_vmaddr as usize);
        let expected_ptr = sect_vmaddr.wrapping_add(expected_slide as u64) as usize as *const u8;

        let mut size_out = 999u64;
        // SAFETY: `buf` contains a valid `MachHeader64` and `sizeofcmds` load command bytes;
        // string literals are NUL-terminated; `size_out` is writable and aligned.
        let found =
            unsafe { getsectiondata(mhp, c"__TEXT".as_ptr().cast(), c"__cstring".as_ptr().cast(), &mut size_out) };
        assert_eq!(found, expected_ptr);
        assert_eq!(size_out, sect_size);

        // Missing section returns null and zeroes size_out.
        // SAFETY: same preconditions as above.
        let missing =
            unsafe { getsectiondata(mhp, c"__TEXT".as_ptr().cast(), c"__nope".as_ptr().cast(), &mut size_out) };
        assert!(missing.is_null());
        assert_eq!(size_out, 0);
    }

    #[test]
    fn getsectiondata_rejects_bad_magic_and_null() {
        let mut size_out = 7u64;
        // SAFETY: passing null pointers is explicitly handled; `size_out` is valid.
        let p = unsafe {
            getsectiondata(core::ptr::null(), c"__TEXT".as_ptr().cast(), c"__text".as_ptr().cast(), &mut size_out)
        };
        assert!(p.is_null());
        assert_eq!(size_out, 0);

        let mh = MachHeader64 { magic: MH_CIGAM_64, ..MachHeader64::default() };
        // SAFETY: `mh` is a valid struct; invalid magic causes immediate return.
        let bad = unsafe { getsectiondata(&mh, c"__TEXT".as_ptr().cast(), c"__text".as_ptr().cast(), &mut size_out) };
        assert!(bad.is_null());
    }
}
