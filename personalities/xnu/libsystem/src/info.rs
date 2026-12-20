//! libsystem_info: address resolution, interface lookup, IPv6 constants,
//! and passwd/group lookups (`<netdb.h>`, `<ifaddrs.h>`, `<pwd.h>`, `<grp.h>`).

use core::ffi::{c_char, c_void};
use poly_libsystem::net::{self, AF_INET, AF_INET6, EAI_NONAME, EAI_OVERFLOW};

#[unsafe(no_mangle)]
static in6addr_any: [u8; 16] = net::IN6ADDR_ANY;

#[unsafe(no_mangle)]
static in6addr_loopback: [u8; 16] = net::IN6ADDR_LOOPBACK;

/// Darwin `struct sockaddr_in` (16 bytes).
#[repr(C)]
struct SockaddrIn {
    sin_len: u8,
    sin_family: u8,
    sin_port: u16,
    sin_addr: [u8; 4],
    sin_zero: [u8; 8],
}

/// Darwin `struct sockaddr_in6` (28 bytes).
#[repr(C)]
struct SockaddrIn6 {
    sin6_len: u8,
    sin6_family: u8,
    sin6_port: u16,
    sin6_flowinfo: u32,
    sin6_addr: [u8; 16],
    sin6_scope_id: u32,
}

/// Darwin `struct addrinfo` (48 bytes on x86-64).
#[repr(C)]
struct AddrInfo {
    ai_flags: i32,
    ai_family: i32,
    ai_socktype: i32,
    ai_protocol: i32,
    ai_addrlen: u32,
    _pad: u32,
    ai_canonname: *mut c_char,
    ai_addr: *mut c_void,
    ai_next: *mut AddrInfo,
}

/// Darwin `struct passwd` (72 bytes on x86-64).
#[repr(C)]
struct Passwd {
    pw_name: *mut c_char,
    pw_passwd: *mut c_char,
    pw_uid: u32,
    pw_gid: u32,
    pw_change: isize,
    pw_class: *mut c_char,
    pw_gecos: *mut c_char,
    pw_dir: *mut c_char,
    pw_shell: *mut c_char,
    pw_expire: isize,
}

/// Darwin `struct group` (32 bytes on x86-64).
#[repr(C)]
struct Group {
    gr_name: *mut c_char,
    gr_passwd: *mut c_char,
    gr_gid: u32,
    _pad: u32,
    gr_mem: *mut *mut c_char,
}

unsafe extern "C" {
    fn malloc(size: usize) -> *mut u8;
    fn free(p: *mut u8);
}

#[unsafe(no_mangle)]
extern "C" fn gai_strerror(ecode: i32) -> *const c_char {
    net::gai_strerror(ecode) as *const c_char
}

#[unsafe(no_mangle)]
unsafe extern "C" fn getaddrinfo(
    node: *const c_char,
    service: *const c_char,
    hints: *const AddrInfo,
    res: *mut *mut AddrInfo,
) -> i32 {
    if res.is_null() {
        return EAI_NONAME;
    }
    // SAFETY: caller provides output pointer.
    unsafe { *res = core::ptr::null_mut() };
    let port: u16 = if !service.is_null() {
        // SAFETY: NUL-terminated numeric port string.
        let r = unsafe { poly_libsystem::cstr::strto(service as *const u8, 10, false, 16) };
        (r.value as u16).to_be()
    } else {
        0
    };
    let (want_family, socktype, protocol) = if !hints.is_null() {
        // SAFETY: caller provides valid hints.
        unsafe { ((*hints).ai_family, (*hints).ai_socktype, (*hints).ai_protocol) }
    } else {
        (0, 0, 0)
    };
    if node.is_null() {
        return EAI_NONAME;
    }
    // SAFETY: caller passes a NUL-terminated node string.
    let node_bytes =
        unsafe { core::slice::from_raw_parts(node as *const u8, poly_libsystem::cstr::strlen(node as *const u8)) };
    let mut v4 = [0u8; 4];
    let mut v6 = [0u8; 16];
    let is_v4 = if node_bytes == b"localhost" {
        v4 = [127, 0, 0, 1];
        true
    } else {
        net::inet_pton_slice(AF_INET, node_bytes, &mut v4) == 1
    };
    let is_v6 = if !is_v4 {
        if node_bytes == b"localhost" {
            v6 = net::IN6ADDR_LOOPBACK;
            true
        } else {
            net::inet_pton_slice(AF_INET6, node_bytes, &mut v6) == 1
        }
    } else {
        false
    };
    if is_v4 && (want_family == 0 || want_family == AF_INET) {
        let total = core::mem::size_of::<AddrInfo>() + core::mem::size_of::<SockaddrIn>();
        // SAFETY: heap allocation for `addrinfo` + `sockaddr_in`.
        let mem = unsafe { malloc(total) };
        if mem.is_null() {
            return EAI_NONAME;
        }
        // SAFETY: `mem` holds both structs contiguously.
        unsafe {
            let sa = mem.add(core::mem::size_of::<AddrInfo>()) as *mut SockaddrIn;
            sa.write(SockaddrIn {
                sin_len: core::mem::size_of::<SockaddrIn>() as u8,
                sin_family: AF_INET as u8,
                sin_port: port,
                sin_addr: v4,
                sin_zero: [0; 8],
            });
            let ai = mem as *mut AddrInfo;
            ai.write(AddrInfo {
                ai_flags: 0,
                ai_family: AF_INET,
                ai_socktype: socktype,
                ai_protocol: protocol,
                ai_addrlen: core::mem::size_of::<SockaddrIn>() as u32,
                _pad: 0,
                ai_canonname: core::ptr::null_mut(),
                ai_addr: sa.cast(),
                ai_next: core::ptr::null_mut(),
            });
            *res = ai;
        }
        return 0;
    }
    if is_v6 && (want_family == 0 || want_family == AF_INET6) {
        let total = core::mem::size_of::<AddrInfo>() + core::mem::size_of::<SockaddrIn6>();
        // SAFETY: heap allocation for `addrinfo` + `sockaddr_in6`.
        let mem = unsafe { malloc(total) };
        if mem.is_null() {
            return EAI_NONAME;
        }
        // SAFETY: `mem` holds both structs contiguously.
        unsafe {
            let sa = mem.add(core::mem::size_of::<AddrInfo>()) as *mut SockaddrIn6;
            sa.write(SockaddrIn6 {
                sin6_len: core::mem::size_of::<SockaddrIn6>() as u8,
                sin6_family: AF_INET6 as u8,
                sin6_port: port,
                sin6_flowinfo: 0,
                sin6_addr: v6,
                sin6_scope_id: 0,
            });
            let ai = mem as *mut AddrInfo;
            ai.write(AddrInfo {
                ai_flags: 0,
                ai_family: AF_INET6,
                ai_socktype: socktype,
                ai_protocol: protocol,
                ai_addrlen: core::mem::size_of::<SockaddrIn6>() as u32,
                _pad: 0,
                ai_canonname: core::ptr::null_mut(),
                ai_addr: sa.cast(),
                ai_next: core::ptr::null_mut(),
            });
            *res = ai;
        }
        return 0;
    }
    EAI_NONAME
}

#[unsafe(no_mangle)]
unsafe extern "C" fn freeaddrinfo(mut ai: *mut AddrInfo) {
    while !ai.is_null() {
        // SAFETY: allocated by `getaddrinfo` as a single block per node.
        unsafe {
            let next = (*ai).ai_next;
            free(ai.cast());
            ai = next;
        }
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn getifaddrs(ifap: *mut *mut c_void) -> i32 {
    if !ifap.is_null() {
        // SAFETY: caller provides output pointer.
        unsafe { *ifap = core::ptr::null_mut() };
    }
    0
}

#[unsafe(no_mangle)]
extern "C" fn freeifaddrs(_ifa: *mut c_void) {}

#[unsafe(no_mangle)]
unsafe extern "C" fn if_nametoindex(name: *const c_char) -> u32 {
    if name.is_null() {
        return 0;
    }
    // SAFETY: caller passes a NUL-terminated interface name.
    if unsafe { poly_libsystem::cstr::strncmp(name as *const u8, c"lo0".as_ptr().cast::<u8>(), 4) } == 0 {
        1
    } else {
        0
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn if_indextoname(ifindex: u32, ifname: *mut c_char) -> *mut c_char {
    if ifindex == 1 && !ifname.is_null() {
        // SAFETY: caller provides `IF_NAMESIZE` (16) byte buffer.
        unsafe { core::ptr::copy_nonoverlapping(c"lo0".as_ptr().cast::<u8>(), ifname as *mut u8, 4) };
        return ifname;
    }
    crate::set_errno(6); // ENXIO
    core::ptr::null_mut()
}

static mut EMPTY_MEM: [*mut c_char; 1] = [core::ptr::null_mut()];
static mut USER_PW: Passwd = Passwd {
    pw_name: c"poly".as_ptr() as *mut c_char,
    pw_passwd: c"*".as_ptr() as *mut c_char,
    pw_uid: 501,
    pw_gid: 20,
    pw_change: 0,
    pw_class: c"".as_ptr() as *mut c_char,
    pw_gecos: c"Poly User".as_ptr() as *mut c_char,
    pw_dir: c"/Users/poly".as_ptr() as *mut c_char,
    pw_shell: c"/bin/sh".as_ptr() as *mut c_char,
    pw_expire: 0,
};
static mut USER_GR: Group = Group {
    gr_name: c"staff".as_ptr() as *mut c_char,
    gr_passwd: c"*".as_ptr() as *mut c_char,
    gr_gid: 20,
    _pad: 0,
    gr_mem: &raw mut EMPTY_MEM as *mut *mut c_char,
};

#[unsafe(no_mangle)]
extern "C" fn getpwuid(uid: u32) -> *mut Passwd {
    if uid == 0 || uid == 501 { &raw mut USER_PW } else { core::ptr::null_mut() }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn getpwnam(name: *const c_char) -> *mut Passwd {
    if name.is_null() {
        return core::ptr::null_mut();
    }
    // SAFETY: caller passes a NUL-terminated user name.
    let n = name as *const u8;
    if unsafe { poly_libsystem::cstr::strncmp(n, c"poly".as_ptr().cast::<u8>(), 5) } == 0
        || unsafe { poly_libsystem::cstr::strncmp(n, c"root".as_ptr().cast::<u8>(), 5) } == 0
    {
        &raw mut USER_PW
    } else {
        core::ptr::null_mut()
    }
}

#[unsafe(no_mangle)]
extern "C" fn getgrgid(gid: u32) -> *mut Group {
    if gid == 0 || gid == 20 { &raw mut USER_GR } else { core::ptr::null_mut() }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn getgrnam(name: *const c_char) -> *mut Group {
    if name.is_null() {
        return core::ptr::null_mut();
    }
    // SAFETY: caller passes a NUL-terminated group name.
    if unsafe { poly_libsystem::cstr::strncmp(name as *const u8, c"staff".as_ptr().cast::<u8>(), 6) } == 0 {
        &raw mut USER_GR
    } else {
        core::ptr::null_mut()
    }
}

#[allow(dead_code)]
const _: i32 = EAI_OVERFLOW;
