//! Mach utility types, constants, and `mach_error_string` for Darwin
//! (`<mach/kern_return.h>`, `<mach/message.h>`, `<mach/mig_errors.h>`).

/// Standard Darwin x86-64 virtual memory page size in bytes.
pub const VM_PAGE_SIZE: usize = 4096;

/// Bitmask for page-aligned offsets on x86-64 Darwin (`VM_PAGE_SIZE - 1`).
pub const VM_PAGE_MASK: usize = 4095;

/// Log2 of `VM_PAGE_SIZE` on x86-64 Darwin.
pub const VM_PAGE_SHIFT: usize = 12;

/// Network Data Representation record (`NDR_record_t`, 8 bytes) used in MIG
/// messages.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NdrRecord {
    pub bytes: [u8; 8],
}

/// Default little-endian x86-64 Darwin `NDR_record`.
pub const NDR_RECORD: NdrRecord = NdrRecord { bytes: [0, 0, 0, 1, 0, 0, 0, 0] };

impl Default for NdrRecord {
    fn default() -> Self {
        NDR_RECORD
    }
}

/// Mach message header (`mach_msg_header_t`, 24 bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MachMsgHeader {
    pub msgh_bits: u32,
    pub msgh_size: u32,
    pub msgh_remote_port: u32,
    pub msgh_local_port: u32,
    pub msgh_voucher_port: u32,
    pub msgh_id: i32,
}

/// Mach absolute time conversion ratio (`mach_timebase_info_data_t`, 8 bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MachTimebaseInfo {
    pub numer: u32,
    pub denom: u32,
}

/// Returns a static NUL-terminated C string describing a Mach `kern_return_t`,
/// IPC message return code, or MIG error code.
pub fn mach_error_string(kr: i32) -> *const u8 {
    let s: &'static [u8] = match kr {
        // <mach/kern_return.h>
        0 => b"(os/kern) successful\0",
        1 => b"(os/kern) invalid address\0",
        2 => b"(os/kern) protection failure\0",
        3 => b"(os/kern) no space available\0",
        4 => b"(os/kern) invalid argument\0",
        5 => b"(os/kern) failure\0",
        6 => b"(os/kern) resource shortage\0",
        7 => b"(os/kern) not receiver\0",
        8 => b"(os/kern) no access\0",
        9 => b"(os/kern) memory failure\0",
        10 => b"(os/kern) memory error\0",
        12 => b"(os/kern) already in set\0",
        13 => b"(os/kern) not in set\0",
        14 => b"(os/kern) name exists\0",
        15 => b"(os/kern) invalid name\0",
        16 => b"(os/kern) invalid task\0",
        17 => b"(os/kern) invalid right\0",
        18 => b"(os/kern) invalid value\0",
        19 => b"(os/kern) urefs overflow\0",
        20 => b"(os/kern) invalid capability\0",
        21 => b"(os/kern) right exists\0",
        22 => b"(os/kern) invalid host\0",
        23 => b"(os/kern) memory present\0",
        24 => b"(os/kern) memory data moved\0",
        25 => b"(os/kern) memory restart copy\0",
        26 => b"(os/kern) invalid processor set\0",
        27 => b"(os/kern) policy limit\0",
        28 => b"(os/kern) invalid policy\0",
        29 => b"(os/kern) invalid object\0",
        30 => b"(os/kern) already waiting\0",
        31 => b"(os/kern) default set\0",
        32 => b"(os/kern) exception protected\0",
        33 => b"(os/kern) invalid ledger\0",
        34 => b"(os/kern) invalid memory control\0",
        35 => b"(os/kern) invalid security\0",
        36 => b"(os/kern) not depressed\0",
        37 => b"(os/kern) terminated\0",
        38 => b"(os/kern) lock set destroyed\0",
        39 => b"(os/kern) lock unstable\0",
        40 => b"(os/kern) lock owned\0",
        41 => b"(os/kern) lock owned self\0",
        42 => b"(os/kern) semaphore destroyed\0",
        43 => b"(os/kern) RPC terminated\0",
        44 => b"(os/kern) relay race\0",
        46 => b"(os/kern) not supported\0",
        47 => b"(os/kern) node down\0",
        48 => b"(os/kern) not waiting\0",
        49 => b"(os/kern) operation timed out\0",
        50 => b"(os/kern) codesign error\0",
        51 => b"(os/kern) policy static\0",
        52 => b"(os/kern) insufficient buffer size\0",
        53 => b"(os/kern) denied\0",
        54 => b"(os/kern) missing KC\0",
        55 => b"(os/kern) invalid KC\0",
        56 => b"(os/kern) not found\0",

        // <mach/message.h> - MACH_SEND_*
        0x1000_0001 => b"(ipc/send) msg too small\0",
        0x1000_0002 => b"(ipc/send) no buffer space\0",
        0x1000_0003 => b"(ipc/send) invalid destination port\0",
        0x1000_0004 => b"(ipc/send) invalid reply port\0",
        0x1000_0005 => b"(ipc/send) invalid memory\0",
        0x1000_0006 => b"(ipc/send) invalid notify port\0",
        0x1000_0007 => b"(ipc/send) invalid right\0",
        0x1000_0008 => b"(ipc/send) invalid msg\0",
        0x1000_0009 => b"(ipc/send) timed out\0",
        0x1000_000a => b"(ipc/send) interrupted\0",
        0x1000_000b => b"(ipc/send) msg dropped\0",
        0x1000_000c => b"(ipc/send) invalid task\0",
        0x1000_000d => b"(ipc/send) invalid data\0",
        0x1000_000e => b"(ipc/send) invalid header\0",
        0x1000_000f => b"(ipc/send) invalid type\0",
        0x1000_0010 => b"(ipc/send) invalid trailer\0",
        0x1000_0011 => b"(ipc/send) invalid voucher port\0",

        // <mach/message.h> - MACH_RCV_*
        0x1000_4001 => b"(ipc/rcv) msg too small\0",
        0x1000_4002 => b"(ipc/rcv) msg too large\0",
        0x1000_4003 => b"(ipc/rcv) timed out\0",
        0x1000_4004 => b"(ipc/rcv) too large\0",
        0x1000_4005 => b"(ipc/rcv) interrupted\0",
        0x1000_4006 => b"(ipc/rcv) port changed\0",
        0x1000_4007 => b"(ipc/rcv) invalid name\0",
        0x1000_4008 => b"(ipc/rcv) invalid data\0",
        0x1000_4009 => b"(ipc/rcv) port died\0",
        0x1000_400a => b"(ipc/rcv) in set\0",
        0x1000_400b => b"(ipc/rcv) header error\0",
        0x1000_400c => b"(ipc/rcv) body error\0",
        0x1000_400d => b"(ipc/rcv) invalid type\0",
        0x1000_400e => b"(ipc/rcv) scatter list too small\0",
        0x1000_400f => b"(ipc/rcv) invalid trailer\0",
        0x1000_4010 => b"(ipc/rcv) in progress\0",

        // <mach/mig_errors.h>
        -300 => b"(ipc/mig) client type check failure\0",
        -301 => b"(ipc/mig) reply port died\0",
        -302 => b"(ipc/mig) server detected error\0",
        -303 => b"(ipc/mig) bad request message ID\0",
        -304 => b"(ipc/mig) bad arguments\0",
        -305 => b"(ipc/mig) no reply should be sent\0",
        -306 => b"(ipc/mig) server raised exception\0",
        -307 => b"(ipc/mig) array not large enough\0",
        -308 => b"(ipc/mig) server died\0",
        -309 => b"(ipc/mig) trailer error\0",
        -310 => b"(ipc/mig) destroy request\0",

        _ => b"(os/kern) unknown error code\0",
    };
    s.as_ptr()
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::mem::size_of;

    fn cstr_bytes(p: *const u8) -> &'static [u8] {
        assert!(!p.is_null());
        let mut len = 0;
        // SAFETY: `mach_error_string` always returns a static NUL-terminated string.
        while unsafe { *p.add(len) } != 0 {
            len += 1;
        }
        // SAFETY: `p` points to `len` readable bytes in a static literal.
        unsafe { core::slice::from_raw_parts(p, len) }
    }

    #[test]
    fn struct_sizes_and_constants() {
        assert_eq!(size_of::<NdrRecord>(), 8);
        assert_eq!(NDR_RECORD.bytes, [0, 0, 0, 1, 0, 0, 0, 0]);
        assert_eq!(NdrRecord::default(), NDR_RECORD);
        assert_eq!(size_of::<MachMsgHeader>(), 24);
        assert_eq!(size_of::<MachTimebaseInfo>(), 8);
        assert_eq!(VM_PAGE_SIZE, 4096);
        assert_eq!(VM_PAGE_MASK, VM_PAGE_SIZE - 1);
        assert_eq!(1usize << VM_PAGE_SHIFT, VM_PAGE_SIZE);
    }

    #[test]
    fn known_mach_error_strings() {
        assert_eq!(cstr_bytes(mach_error_string(0)), b"(os/kern) successful");
        assert_eq!(cstr_bytes(mach_error_string(5)), b"(os/kern) failure");
        assert_eq!(cstr_bytes(mach_error_string(15)), b"(os/kern) invalid name");
        assert_eq!(cstr_bytes(mach_error_string(17)), b"(os/kern) invalid right");
        assert_eq!(cstr_bytes(mach_error_string(18)), b"(os/kern) invalid value");
        assert_eq!(cstr_bytes(mach_error_string(0x1000_0003)), b"(ipc/send) invalid destination port");
        assert_eq!(cstr_bytes(mach_error_string(0x1000_4003)), b"(ipc/rcv) timed out");
        assert_eq!(cstr_bytes(mach_error_string(-300)), b"(ipc/mig) client type check failure");
    }

    #[test]
    fn unknown_and_stable_pointer() {
        let p1 = mach_error_string(9999);
        let p2 = mach_error_string(9999);
        assert_eq!(p1, p2);
        assert_eq!(cstr_bytes(p1), b"(os/kern) unknown error code");
    }
}
