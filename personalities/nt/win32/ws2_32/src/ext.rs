//! The extension functions `WSAIoctl(SIO_GET_EXTENSION_FUNCTION_POINTER)` hands out (Learn:
//! "WSAIoctl", "SIO_GET_EXTENSION_FUNCTION_POINTER"; `mswsock.h`, `ws2def.h` for the GUIDs). Chrome
//! asks every UDP socket for `WSARecvMsg` and calls it through the pointer; `WSASendMsg` is the
//! same kind. `AcceptEx`, `GetAcceptExSockaddrs`, `ConnectEx`, `DisconnectEx` and `TransmitFile`
//! are `mswsock.dll`'s: the pointer is its export of that name (the same pointer for every socket,
//! as on Windows).

use crate::sock::{Overlapped, Socket, WsaBuf};
use crate::{Handle, fail};
use poly_winsock::consts::*;

#[cfg_attr(target_arch = "x86", link(name = "kernel32", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "kernel32", kind = "raw-dylib"))]
unsafe extern "system" {
    fn LoadLibraryW(name: *const u16) -> Handle;
    fn GetProcAddress(module: Handle, name: *const u8) -> usize;
}

/// `mswsock.dll`'s export `name` (loaded on first use).
fn mswsock(name: &core::ffi::CStr) -> Option<usize> {
    let dll: [u16; 12] = [109, 115, 119, 115, 111, 99, 107, 46, 100, 108, 108, 0];
    // SAFETY: kernel32 calls with NUL-terminated names.
    unsafe {
        let m = LoadLibraryW(dll.as_ptr());
        if m == 0 {
            return None;
        }
        let f = GetProcAddress(m, name.as_ptr().cast());
        (f != 0).then_some(f)
    }
}

/// The function a GUID names, or `None` for one Poly does not know.
pub fn pointer(guid: &[u8]) -> Option<usize> {
    match extension_by_guid(guid)? {
        Extension::WsaRecvMsg => Some(WSARecvMsg as *const () as usize),
        Extension::WsaSendMsg => Some(WSASendMsg as *const () as usize),
        Extension::AcceptEx => mswsock(c"AcceptEx"),
        Extension::GetAcceptExSockaddrs => mswsock(c"GetAcceptExSockaddrs"),
        Extension::ConnectEx => mswsock(c"ConnectEx"),
        Extension::DisconnectEx => mswsock(c"DisconnectEx"),
        Extension::TransmitFile => mswsock(c"TransmitFile"),
    }
}

/// `WSAMSG` (`ws2def.h`, x64): `name` 0, `namelen` 8, `lpBuffers` 16, `dwBufferCount` 24, `Control`
/// (`WSABUF`) 32, `dwFlags` 48.
#[repr(C)]
pub struct WsaMsg {
    pub name: *mut u8,
    pub name_len: i32,
    pub buffers: *mut WsaBuf,
    pub buffer_count: u32,
    pub control: WsaBuf,
    pub flags: u32,
}

type Routine = Option<unsafe extern "system" fn(u32, u32, *mut Overlapped, u32)>;

/// `WSARecvMsg(s, lpMsg, lpdwNumberOfBytesRecvd, lpOverlapped, lpCompletionRoutine)`: a receive
/// with the sender's address (`lpMsg->name`); no control data is ever returned.
#[allow(non_snake_case)]
pub unsafe extern "system" fn WSARecvMsg(
    s: Socket,
    msg: *mut WsaMsg,
    received: *mut u32,
    ov: *mut Overlapped,
    routine: Routine,
) -> i32 {
    if msg.is_null() {
        return fail(WSAEFAULT);
    }
    // SAFETY: the caller's WSAMSG.
    unsafe {
        let m = &mut *msg;
        let mut flags = m.flags;
        let r = crate::sock::WSARecvFrom(
            s,
            m.buffers,
            m.buffer_count,
            received,
            &mut flags,
            m.name,
            if m.name.is_null() { core::ptr::null_mut() } else { &mut m.name_len },
            ov,
            routine,
        );
        m.control.len = 0;
        m.flags = if r == 0 { flags } else { m.flags };
        r
    }
}

/// `WSASendMsg(s, lpMsg, dwFlags, lpNumberOfBytesSent, lpOverlapped, lpCompletionRoutine)`.
#[allow(non_snake_case)]
pub unsafe extern "system" fn WSASendMsg(
    s: Socket,
    msg: *const WsaMsg,
    flags: u32,
    sent: *mut u32,
    ov: *mut Overlapped,
    routine: Routine,
) -> i32 {
    if msg.is_null() {
        return fail(WSAEFAULT);
    }
    // SAFETY: the caller's WSAMSG.
    unsafe {
        let m = &*msg;
        crate::sock::WSASendTo(s, m.buffers, m.buffer_count, sent, flags, m.name, m.name_len, ov, routine)
    }
}
