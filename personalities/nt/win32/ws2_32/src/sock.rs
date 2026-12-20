//! The socket calls (Learn's page of each). A `SOCKET` is a handle to an
//! endpoint on `\Device\Afd`; each call is one or two of the device's
//! requests, its `NTSTATUS` turned into a WSA error by
//! `poly_winsock::error`.
//!
//! Overlapped I/O (`WSASend`, `WSARecv`, `WSASendTo`, `WSARecvFrom` with
//! an `OVERLAPPED`): the request is made with the `OVERLAPPED` as its
//! status block (`Internal` holds the status, `InternalHigh` the count, as
//! Learn's "OVERLAPPED" describes) and its `hEvent` as the event; a
//! request that cannot finish at once returns `WSA_IO_PENDING` and the
//! device completes it later. A completion routine runs as the request's
//! APC, at the thread's next alertable wait. Requests with more than one
//! buffer, and `WSARecvFrom`'s address, are done synchronously and then
//! reported as completed (the event set, the routine called at once).

use crate::afd::{self, IoStatusBlock};
use crate::{Handle, check_started, fail, set_error};
use alloc::vec::Vec;
use poly_winsock::afd as proto;
use poly_winsock::consts::*;
use poly_winsock::error::{STATUS_BUFFER_OVERFLOW, STATUS_PENDING, STATUS_SUCCESS, wsa_of_status};
use poly_winsock::{addr, poll};

pub type Socket = usize;

fn handle(s: Socket) -> Handle {
    s as Handle
}

fn is_error(status: u32) -> bool {
    status >= 0xC000_0000
}

/// One request on socket `s`: `Information`, or the WSA error.
fn call(s: Socket, code: u32, input: &[u8], output: &mut [u8]) -> Result<usize, u32> {
    check_started()?;
    let (status, info) = afd::ioctl(handle(s), code, input, output);
    if is_error(status) {
        return Err(wsa_of_status(status));
    }
    Ok(info)
}

/// The bytes of a socket address argument.
unsafe fn sockaddr_in<'a>(name: *const u8, len: i32) -> Result<&'a [u8], u32> {
    if name.is_null() || len < 0 {
        return Err(WSAEFAULT);
    }
    // SAFETY: the caller's `len` bytes.
    Ok(unsafe { core::slice::from_raw_parts(name, len as usize) })
}

/// Copy an address result to `(addr, len)`: `WSAEFAULT` if `*len` is too
/// small; nothing if `addr` is null.
unsafe fn sockaddr_out(bytes: &[u8], out: *mut u8, len: *mut i32) -> Result<(), u32> {
    if out.is_null() {
        return Ok(());
    }
    if len.is_null() {
        return Err(WSAEFAULT);
    }
    // SAFETY: the caller's length and buffer.
    unsafe {
        if *len < 0 || (*len as usize) < bytes.len() {
            return Err(WSAEFAULT);
        }
        core::ptr::copy_nonoverlapping(bytes.as_ptr(), out, bytes.len());
        *len = bytes.len() as i32;
    }
    Ok(())
}

fn ret(r: Result<i32, u32>) -> i32 {
    r.unwrap_or_else(fail)
}

fn ret_socket(r: Result<Socket, u32>) -> Socket {
    r.unwrap_or_else(|e| {
        set_error(e);
        INVALID_SOCKET
    })
}

/// A call that made a socket: success leaves the last error 0 (as Windows' do).
fn made(s: Socket) -> Socket {
    set_error(0);
    s
}

// ----- socket, bind, listen, accept, connect, shutdown, closesocket

fn new_socket(af: i32, ty: i32, protocol: i32, inherit: bool) -> Result<Socket, u32> {
    check_started()?;
    let req = proto::check_socket(af, ty, protocol)?;
    let h = afd::open_endpoint(inherit).map_err(|s| if s == 0xC000_0002 { WSAENETDOWN } else { WSAEMFILE })?;
    let (status, _) = afd::ioctl(h, proto::SOCKET, &req.encode(), &mut []);
    if is_error(status) {
        afd::close(h);
        return Err(match wsa_of_status(status) {
            WSAEOPNOTSUPP => WSAENETDOWN,
            e => e,
        });
    }
    Ok(h as Socket)
}

/// `socket`.
#[unsafe(no_mangle)]
pub extern "system" fn socket(af: i32, ty: i32, protocol: i32) -> Socket {
    match new_socket(af, ty, protocol, true) {
        Ok(s) => made(s),
        Err(e) => ret_socket(Err(e)),
    }
}

/// `WSASocketW`: `lpProtocolInfo` is only taken as the record `WSADuplicateSocketW` made (a socket
/// handed over by another process, ADR 0155; any other record is `WSAEINVAL`); the group is not
/// supported; `WSA_FLAG_OVERLAPPED` is how every Poly socket works anyway.
#[unsafe(no_mangle)]
pub extern "system" fn WSASocketW(af: i32, ty: i32, protocol: i32, info: *const u8, group: u32, flags: u32) -> Socket {
    /// `WSA_FLAG_*` (`winsock2.h`): overlapped, the multipoint ones, access system security, no
    /// handle inherit, registered I/O.
    const KNOWN_FLAGS: u32 = 0x1 | 0x2 | 0x4 | 0x8 | 0x10 | 0x40 | 0x80 | 0x100;
    if let Err(e) = check_started() {
        set_error(e);
        return INVALID_SOCKET;
    }
    if flags & !KNOWN_FLAGS != 0 {
        return ret_socket(Err(WSAEPROTOTYPE));
    }
    if group != 0 {
        return ret_socket(Err(WSAEINVAL));
    }
    if !info.is_null() {
        // SAFETY: the caller's WSAPROTOCOL_INFOW.
        return match unsafe { crate::events::from_protocol_info(info) } {
            Ok(s) => made(s),
            Err(e) => ret_socket(Err(e)),
        };
    }
    if af == -1 && ty == -1 && protocol == -1 {
        // `FROM_PROTOCOL_INFO` with no record to take them from.
        return ret_socket(Err(WSAESOCKTNOSUPPORT));
    }
    match new_socket(af, ty, protocol, flags & WSA_FLAG_NO_HANDLE_INHERIT == 0) {
        Ok(s) => made(s),
        Err(e) => ret_socket(Err(e)),
    }
}

/// `WSASocketA`.
#[unsafe(no_mangle)]
pub extern "system" fn WSASocketA(af: i32, ty: i32, protocol: i32, info: *const u8, g: u32, flags: u32) -> Socket {
    WSASocketW(af, ty, protocol, info, g, flags)
}

/// `bind`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn bind(s: Socket, name: *const u8, len: i32) -> i32 {
    // SAFETY: the caller's address.
    ret(unsafe { sockaddr_in(name, len) }.and_then(|a| call(s, proto::BIND, a, &mut []).map(|_| 0)))
}

/// `listen`.
#[unsafe(no_mangle)]
pub extern "system" fn listen(s: Socket, backlog: i32) -> i32 {
    ret(call(s, proto::LISTEN, &(backlog.max(0) as u32).to_le_bytes(), &mut []).map(|_| 0))
}

fn accept_into(s: Socket, peer: &mut [u8; addr::MAX_SIZE]) -> Result<(Socket, usize), u32> {
    check_started()?;
    crate::events::after_accept(s);
    let new = afd::open_endpoint(true).map_err(|_| WSAEMFILE)?;
    match call(s, proto::ACCEPT, &(new as u64).to_le_bytes(), peer) {
        Ok(n) => Ok((new as Socket, n)),
        Err(e) => {
            afd::close(new);
            Err(e)
        }
    }
}

/// `accept`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn accept(s: Socket, out: *mut u8, len: *mut i32) -> Socket {
    let mut peer = [0u8; addr::MAX_SIZE];
    ret_socket(accept_into(s, &mut peer).and_then(|(new, n)| {
        // SAFETY: the caller's buffer and length.
        match unsafe { sockaddr_out(&peer[..n], out, len) } {
            Ok(()) => Ok(new),
            Err(e) => {
                afd::close(handle(new));
                Err(e)
            }
        }
    }))
}

/// `connect`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn connect(s: Socket, name: *const u8, len: i32) -> i32 {
    // SAFETY: the caller's address.
    let r = unsafe { sockaddr_in(name, len) }.and_then(|a| call(s, proto::CONNECT, a, &mut []).map(|_| 0));
    match r {
        Ok(_) => crate::events::connected(s),
        Err(WSAEWOULDBLOCK) => crate::events::connecting(s),
        Err(_) => {}
    }
    ret(r)
}

/// `WSAConnect`: `connect`; connect data and quality of service are not
/// supported (ignored).
#[unsafe(no_mangle)]
pub unsafe extern "system" fn WSAConnect(
    s: Socket,
    name: *const u8,
    len: i32,
    _caller: *const u8,
    _callee: *mut u8,
    _sqos: *const u8,
    _gqos: *const u8,
) -> i32 {
    // SAFETY: as `connect`.
    unsafe { connect(s, name, len) }
}

/// `shutdown`.
#[unsafe(no_mangle)]
pub extern "system" fn shutdown(s: Socket, how: i32) -> i32 {
    let r = call(s, proto::SHUTDOWN, &(how as u32).to_le_bytes(), &mut []).map(|_| 0);
    if r.is_ok() {
        crate::events::local_shutdown(s, how == SD_RECEIVE || how == SD_BOTH);
    }
    ret(r)
}

/// `closesocket`: `WSAENOTSOCK` for a handle that is not a socket.
#[unsafe(no_mangle)]
pub extern "system" fn closesocket(s: Socket) -> i32 {
    if let Err(e) = check_started() {
        return fail(e);
    }
    if afd::info(handle(s)).is_none() {
        // An endpoint that never got a socket is still ours to close.
        let mut out = [0u8; proto::Info::SIZE];
        let (status, _) = afd::ioctl(handle(s), proto::INFO, &[], &mut out);
        if is_error(status) {
            // A socket whose handle was closed with `CloseHandle` is still in Winsock's table:
            // closing it again succeeds once.
            if afd::forget_orphan(handle(s)) {
                crate::events::forget(s);
                return 0;
            }
            return fail(WSAENOTSOCK);
        }
    }
    crate::events::forget(s);
    afd::close(handle(s));
    // Sockets made from one `WSADuplicateSocketW` record end together.
    for sib in crate::events::siblings_of(s) {
        crate::events::forget(sib);
        afd::close(handle(sib));
    }
    0
}

// ----- names and options

fn name_of(s: Socket, peer: bool, out: *mut u8, len: *mut i32) -> i32 {
    let mut b = [0u8; addr::MAX_SIZE];
    // SAFETY: the caller's length, if there is one.
    if len.is_null() || unsafe { *len } < 0 {
        // Learn ("getsockname"): a missing or negative length is invalid before anything else.
        return fail(WSAEFAULT);
    }
    ret(call(s, proto::NAME, &u32::from(peer).to_le_bytes(), &mut b).and_then(|n| {
        if out.is_null() {
            return Err(WSAEFAULT);
        }
        // SAFETY: the caller's buffer and length.
        unsafe { sockaddr_out(&b[..n], out, len) }.map(|()| 0)
    }))
}

/// `getsockname`.
#[unsafe(no_mangle)]
pub extern "system" fn getsockname(s: Socket, out: *mut u8, len: *mut i32) -> i32 {
    name_of(s, false, out, len)
}

/// `getpeername`.
#[unsafe(no_mangle)]
pub extern "system" fn getpeername(s: Socket, out: *mut u8, len: *mut i32) -> i32 {
    name_of(s, true, out, len)
}

/// `setsockopt`: a negative length is `WSAENOBUFS`; the value's own rules are the device's.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn setsockopt(s: Socket, level: i32, name: i32, value: *const u8, len: i32) -> i32 {
    if len < 0 {
        return fail(WSAENOBUFS);
    }
    if value.is_null() && len > 0 {
        return fail(WSAEFAULT);
    }
    let mut b = proto::option_header(level, name).to_vec();
    if len > 0 {
        // SAFETY: the caller's `len` bytes.
        b.extend_from_slice(unsafe { core::slice::from_raw_parts(value, len as usize) });
    }
    ret(call(s, proto::SET_OPTION, &b, &mut []).map(|_| 0))
}

/// `getsockopt`: the value in its own size (a BOOL of some options is one byte, `SO_PROTOCOL_INFOW`
/// 628) and its length; a buffer shorter than the value is `WSAEFAULT` with the length as given;
/// an unknown level or option sets the length to 0; a 4-byte value read into a longer buffer
/// zeroes the next 4 bytes.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn getsockopt(s: Socket, level: i32, name: i32, value: *mut u8, len: *mut i32) -> i32 {
    if value.is_null() || len.is_null() {
        return fail(WSAEFAULT);
    }
    let mut out = [0u8; 640];
    // Reading SO_ERROR takes the endpoint's error: one reader at a time (see `afd::so_error_guard`).
    let one_at_a_time = (level == SOL_SOCKET && name == SO_ERROR).then(afd::so_error_guard);
    let r = call(s, proto::GET_OPTION, &proto::option_header(level, name), &mut out);
    drop(one_at_a_time);
    match r {
        Ok(n) => {
            // SAFETY: the caller's buffer and length.
            unsafe {
                let have = *len;
                if have <= 0 || (have as usize) < n {
                    return fail(WSAEFAULT);
                }
                core::ptr::copy_nonoverlapping(out.as_ptr(), value, n);
                if n == 4 && have >= 8 {
                    core::ptr::write_bytes(value.add(4), 0, 4);
                }
                *len = n as i32;
            }
            0
        }
        Err(e) => {
            if e == WSAEINVAL || e == WSAENOPROTOOPT && !proto::option_known(level, name) {
                // The length of an option that does not exist is 0.
                // SAFETY: the caller's length (checked non-null).
                unsafe { *len = 0 };
            }
            fail(e)
        }
    }
}

/// `ioctlsocket`: `FIONBIO` (refused with `WSAEINVAL` while an event selection is active),
/// `FIONREAD`, `SIOCATMARK` (always true: Poly's stack has no out-of-band data); any other
/// command `WSAEOPNOTSUPP`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn ioctlsocket(s: Socket, cmd: i32, arg: *mut u32) -> i32 {
    if arg.is_null() {
        return fail(WSAEFAULT);
    }
    // SAFETY: the caller's argument.
    let r = unsafe {
        match cmd as u32 {
            FIONBIO => {
                if *arg == 0 && crate::events::is_selected(s) {
                    // Learn ("WSAEventSelect"): the socket stays non-blocking while selected.
                    check_started().and(Err(WSAEINVAL))
                } else {
                    call(s, proto::SET_NONBLOCKING, &u32::from(*arg != 0).to_le_bytes(), &mut []).map(|_| 0)
                }
            }
            FIONREAD => {
                let mut b = [0u8; 4];
                call(s, proto::READABLE, &[], &mut b).map(|_| {
                    *arg = u32::from_le_bytes(b);
                    0
                })
            }
            SIOCATMARK => call(s, proto::INFO, &[], &mut [0u8; proto::Info::SIZE]).map(|_| {
                *arg = 1;
                0
            }),
            _ => check_started().and(Err(WSAEOPNOTSUPP)),
        }
    };
    ret(r)
}

/// `WSAIoctl`: the `ioctlsocket` codes; `SIO_KEEPALIVE_VALS` (TCP: `SO_KEEPALIVE` on for non-zero
/// `onoff`, the idle time and interval in milliseconds, kept in seconds), `SIO_UDP_CONNRESET` and
/// `SIO_UDP_NETRESET` (datagram sockets: accepted), `SIO_GET_INTERFACE_LIST`, `SIO_BASE_HANDLE`, and
/// `SIO_GET_EXTENSION_FUNCTION_POINTER` ([`crate::ext`]). Overlapped control codes are not there.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn WSAIoctl(
    s: Socket,
    code: u32,
    input: *const u8,
    input_len: u32,
    output: *mut u8,
    output_len: u32,
    returned: *mut u32,
    overlapped: *mut u8,
    _routine: *const u8,
) -> i32 {
    if let Err(e) = check_started() {
        return fail(e);
    }
    let Some(info) = afd::info(handle(s)) else { return fail(WSAENOTSOCK) };
    let bytes = |n: u32| {
        if !returned.is_null() {
            // SAFETY: the caller's count.
            unsafe { *returned = n };
        }
    };
    // Every code but the ones a program may call without a count writes it (with no OVERLAPPED
    // the count is mandatory).
    let needs_count = overlapped.is_null() && returned.is_null();
    let ptr_size = core::mem::size_of::<usize>();
    match code {
        FIONBIO => {
            if input.is_null() || input_len < 4 {
                return fail(WSAEFAULT);
            }
            let mut v = 0u32;
            // SAFETY: four bytes of the caller's input.
            unsafe { core::ptr::copy_nonoverlapping(input, (&raw mut v).cast::<u8>(), 4) };
            // SAFETY: a local.
            unsafe { ioctlsocket(s, FIONBIO as i32, &mut v) }
        }
        FIONREAD | SIOCATMARK => {
            if output.is_null() || output_len < 4 {
                return fail(WSAEFAULT);
            }
            let mut v = 0u32;
            // SAFETY: a local.
            let r = unsafe { ioctlsocket(s, code as i32, &mut v) };
            if r == 0 {
                // SAFETY: four bytes of the caller's output.
                unsafe { core::ptr::copy_nonoverlapping((&raw const v).cast::<u8>(), output, 4) };
                bytes(4);
            }
            r
        }
        SIO_KEEPALIVE_VALS => {
            if input.is_null() || input_len < 12 || needs_count {
                return fail(WSAEFAULT);
            }
            if info.ty != SOCK_STREAM {
                return fail(WSAEOPNOTSUPP);
            }
            // SAFETY: twelve bytes of the caller's `tcp_keepalive`: onoff, time, interval.
            let (onoff, time, interval) = unsafe {
                (
                    core::ptr::read_unaligned(input.cast::<u32>()),
                    core::ptr::read_unaligned(input.add(4).cast::<u32>()),
                    core::ptr::read_unaligned(input.add(8).cast::<u32>()),
                )
            };
            let on = onoff != 0;
            // SAFETY: values on the stack.
            let mut r = unsafe { setsockopt(s, SOL_SOCKET, SO_KEEPALIVE, [u8::from(on)].as_ptr(), 1) };
            if r == 0 && on {
                for (name, ms) in [(TCP_KEEPALIVE, time), (TCP_KEEPINTVL, interval)] {
                    if ms > 0 && r == 0 {
                        let secs = (ms / 1000).max(1);
                        // SAFETY: a value on the stack.
                        r = unsafe { setsockopt(s, IPPROTO_TCP, name, secs.to_le_bytes().as_ptr(), 4) };
                    }
                }
            }
            if r == 0 {
                bytes(0);
            }
            r
        }
        SIO_UDP_CONNRESET | SIO_UDP_NETRESET => {
            if input.is_null() || input_len < 1 || needs_count {
                return fail(WSAEFAULT);
            }
            if info.ty != SOCK_DGRAM {
                return fail(WSAEINVAL);
            }
            bytes(0);
            0
        }
        SIO_GET_INTERFACE_LIST => {
            if needs_count || output.is_null() {
                return fail(WSAEFAULT);
            }
            let mut raw = [0u8; proto::IF_LIST_MAX_BYTES];
            let records = match afd::control() {
                Ok(h) => match afd::ioctl(h, proto::IF_LIST, &[], &mut raw) {
                    (STATUS_SUCCESS, n) => proto::decode_if_list(&raw[..n.min(raw.len())]),
                    _ => Vec::new(),
                },
                Err(_) => Vec::new(),
            };
            let encoded = proto::encode_interface_list(&records);
            bytes(encoded.len() as u32);
            if (output_len as usize) < encoded.len() {
                return fail(WSAEFAULT);
            }
            // SAFETY: `output` is non-null and holds at least `encoded.len()` bytes.
            unsafe { core::ptr::copy_nonoverlapping(encoded.as_ptr(), output, encoded.len()) };
            0
        }
        SIO_BASE_HANDLE => {
            if output.is_null() || (output_len as usize) < ptr_size || needs_count {
                return fail(WSAEFAULT);
            }
            // SAFETY: `ptr_size` bytes of the caller's output.
            unsafe { core::ptr::write_unaligned(output.cast::<usize>(), s) };
            bytes(ptr_size as u32);
            0
        }
        SIO_GET_EXTENSION_FUNCTION_POINTER => {
            if input.is_null() || input_len < 16 || output.is_null() || (output_len as usize) < ptr_size || needs_count
            {
                return fail(WSAEFAULT);
            }
            // SAFETY: sixteen bytes of the caller's GUID.
            let guid = unsafe { core::slice::from_raw_parts(input, 16) };
            match crate::ext::pointer(guid) {
                Some(f) => {
                    // SAFETY: `ptr_size` bytes of the caller's output.
                    unsafe { core::ptr::write_unaligned(output.cast::<usize>(), f) };
                    bytes(ptr_size as u32);
                    0
                }
                None => fail(WSAEINVAL),
            }
        }
        _ => fail(WSAEOPNOTSUPP),
    }
}

// ----- send and receive

fn send_req(flags: u32, buf: *const u8, len: usize, to: Option<&[u8]>) -> Result<proto::SendReq, u32> {
    let mut req = proto::SendReq { flags, addr_len: 0, buf: buf as u64, len: len as u64, addr: [0; addr::MAX_SIZE] };
    if let Some(t) = to {
        let n = t.len().min(addr::MAX_SIZE);
        req.addr[..n].copy_from_slice(&t[..n]);
        req.addr_len = n as u32;
    }
    Ok(req)
}

fn check_send_flags(flags: i32) -> Result<(), u32> {
    if flags & MSG_OOB != 0 {
        return Err(WSAEOPNOTSUPP);
    }
    if flags & !(MSG_DONTROUTE | MSG_PARTIAL | MSG_PUSH_IMMEDIATE) != 0 {
        return Err(WSAEOPNOTSUPP);
    }
    Ok(())
}

fn recv_flags(flags: i32) -> Result<u32, u32> {
    if flags & MSG_OOB != 0 {
        // There is never urgent data: Learn ("recv"): `WSAEWOULDBLOCK` for a non-blocking read of it.
        return Err(WSAEWOULDBLOCK);
    }
    if flags & !(MSG_PEEK | MSG_WAITALL | MSG_PUSH_IMMEDIATE) != 0 {
        return Err(WSAEOPNOTSUPP);
    }
    let mut f = 0;
    if flags & MSG_PEEK != 0 {
        f |= proto::FLAG_PEEK;
    }
    if flags & MSG_WAITALL != 0 {
        f |= proto::FLAG_WAITALL;
    }
    Ok(f)
}

fn do_send(s: Socket, buf: *const u8, len: usize, flags: i32, to: Option<&[u8]>) -> Result<usize, u32> {
    check_send_flags(flags)?;
    if buf.is_null() && len > 0 {
        return Err(WSAEFAULT);
    }
    let req = send_req(0, buf, len, to)?;
    check_started()?;
    let (status, info) = afd::ioctl(handle(s), proto::SEND, &req.encode(), &mut []);
    // A datagram that is too long completes with a warning status: still an error for the program.
    let r = if is_error(status) || status == STATUS_BUFFER_OVERFLOW { Err(wsa_of_status(status)) } else { Ok(info) };
    if r == Err(WSAEWOULDBLOCK) {
        crate::events::after_send_blocked(s);
    }
    r
}

/// A receive: the count and the sender's address bytes (datagrams).
/// A datagram longer than the buffer is `WSAEMSGSIZE` (Learn: "recv").
fn do_recv(s: Socket, buf: *mut u8, len: usize, flags: u32) -> Result<(usize, proto::RecvReply), u32> {
    check_started()?;
    if buf.is_null() && len > 0 {
        // Windows looks at the connection first: a peek of nothing tells whether there is one.
        let probe = proto::RecvReq { flags: proto::FLAG_PEEK, buf: 0, len: 0 };
        let mut out = [0u8; proto::RecvReply::SIZE];
        let (status, _) = afd::ioctl(handle(s), proto::RECV, &probe.encode(), &mut out);
        if is_error(status) && wsa_of_status(status) != WSAEWOULDBLOCK {
            return Err(wsa_of_status(status));
        }
        return Err(WSAEFAULT);
    }
    let req = proto::RecvReq { flags, buf: buf as u64, len: len as u64 };
    let mut out = [0u8; proto::RecvReply::SIZE];
    let (status, info) = afd::ioctl(handle(s), proto::RECV, &req.encode(), &mut out);
    crate::events::after_recv(s);
    if is_error(status) {
        return Err(wsa_of_status(status));
    }
    let reply = proto::RecvReply::decode(&out).ok_or(WSAEFAULT)?;
    if status == STATUS_BUFFER_OVERFLOW {
        return Err(WSAEMSGSIZE);
    }
    Ok((info, reply))
}

fn count(n: usize) -> i32 {
    n.min(i32::MAX as usize) as i32
}

/// `send`.
#[unsafe(no_mangle)]
pub extern "system" fn send(s: Socket, buf: *const u8, len: i32, flags: i32) -> i32 {
    if len < 0 {
        return fail(WSAEFAULT);
    }
    ret(do_send(s, buf, len as usize, flags, None).map(count))
}

/// `sendto`: the destination is ignored by a connected stream.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn sendto(
    s: Socket,
    buf: *const u8,
    len: i32,
    flags: i32,
    to: *const u8,
    tolen: i32,
) -> i32 {
    if len < 0 {
        return fail(WSAEFAULT);
    }
    let dest = if to.is_null() {
        None
    } else {
        // SAFETY: the caller's address.
        match unsafe { sockaddr_in(to, tolen) } {
            Ok(d) => Some(d),
            Err(e) => return fail(e),
        }
    };
    ret(do_send(s, buf, len as usize, flags, dest).map(count))
}

/// `recv`.
#[unsafe(no_mangle)]
pub extern "system" fn recv(s: Socket, buf: *mut u8, len: i32, flags: i32) -> i32 {
    // A negative length is a bad buffer, but the state of the connection comes first (the sheet's
    // `not_connected`): the call goes through the same probe as a NULL buffer.
    let (buf, len) = if len < 0 { (core::ptr::null_mut(), 1) } else { (buf, len as usize) };
    ret(recv_flags(flags).and_then(|f| do_recv(s, buf, len, f)).map(|(n, _)| count(n)))
}

/// `recvfrom`: the sender's address for a datagram socket.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn recvfrom(
    s: Socket,
    buf: *mut u8,
    len: i32,
    flags: i32,
    from: *mut u8,
    fromlen: *mut i32,
) -> i32 {
    if len < 0 || (!from.is_null() && fromlen.is_null()) {
        return fail(WSAEFAULT);
    }
    if !from.is_null()
        && let Some(info) = afd::info(handle(s))
        && let Some(need) = addr::size_of_family(info.family)
        // SAFETY: the caller's length (checked non-null above).
        && unsafe { *fromlen } < need as i32
    {
        // Learn ("recvfrom"): too small an address buffer is WSAEFAULT, and the datagram stays queued.
        return fail(WSAEFAULT);
    }
    let r = recv_flags(flags).and_then(|f| do_recv(s, buf, len as usize, f)).and_then(|(n, reply)| {
        if reply.from_len > 0 {
            // SAFETY: the caller's buffer and length.
            unsafe { sockaddr_out(&reply.from[..reply.from_len as usize], from, fromlen) }?;
        }
        Ok(count(n))
    });
    ret(r)
}

/// `WSABUF` (`ws2def.h`): `ULONG len; CHAR *buf;` (16 bytes on x64).
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct WsaBuf {
    pub len: u32,
    pub buf: *mut u8,
}

/// `WSAOVERLAPPED` (`OVERLAPPED`, `minwinbase.h`).
#[repr(C)]
#[derive(Debug)]
pub struct Overlapped {
    pub internal: usize,
    pub internal_high: usize,
    pub offset: u64,
    pub event: Handle,
}

type CompletionRoutine = unsafe extern "system" fn(error: u32, transferred: u32, ov: *mut Overlapped, flags: u32);

/// The APC that turns a completed request into a call of the program's
/// completion routine (`PIO_APC_ROUTINE`: context, status block,
/// reserved).
unsafe extern "system" fn completion_apc(context: *const u8, iosb: *mut IoStatusBlock, _reserved: u32) {
    // SAFETY: the context is the program's routine and the status block
    // its OVERLAPPED, as `overlapped` set them.
    unsafe {
        let routine: CompletionRoutine = core::mem::transmute(context);
        let status = (*iosb).status as u32;
        let error = if is_error(status) { wsa_of_status(status) } else { 0 };
        routine(error, (*iosb).information as u32, iosb.cast::<Overlapped>(), 0);
    }
}

fn buffers<'a>(bufs: *const WsaBuf, n: u32) -> Result<&'a [WsaBuf], u32> {
    if bufs.is_null() || n == 0 {
        return Err(WSAEFAULT);
    }
    // SAFETY: the caller's array of `n` buffers.
    Ok(unsafe { core::slice::from_raw_parts(bufs, n as usize) })
}

/// Report a request done synchronously through its `OVERLAPPED`, as a
/// completion would.
unsafe fn complete_now(ov: *mut Overlapped, routine: Option<CompletionRoutine>, n: usize) {
    // SAFETY: the caller's OVERLAPPED.
    unsafe {
        (*ov).internal = STATUS_SUCCESS as usize;
        (*ov).internal_high = n;
        if (*ov).event != 0 {
            crate::SetEvent((*ov).event);
        }
        if let Some(r) = routine {
            r(0, n as u32, ov, 0);
        }
    }
}

/// Make an overlapped request; `Ok(Some(n))` when it finished at once.
unsafe fn overlapped(
    s: Socket,
    code: u32,
    input: &[u8],
    output: &mut [u8],
    ov: *mut Overlapped,
    routine: Option<CompletionRoutine>,
) -> Result<Option<usize>, u32> {
    check_started()?;
    // SAFETY: the caller's OVERLAPPED, which outlives the request.
    unsafe {
        (*ov).internal = STATUS_PENDING as usize;
        (*ov).internal_high = 0;
        let (apc, ctx) = match routine {
            Some(r) => (completion_apc as *const u8, r as *const u8),
            // A completion port's packet carries the OVERLAPPED (the request's context), as on Windows.
            None => (core::ptr::null(), ov.cast_const().cast::<u8>()),
        };
        let status = afd::ioctl_overlapped(handle(s), (*ov).event, apc, ctx, ov.cast(), code, input, output);
        if status == STATUS_PENDING {
            return Ok(None);
        }
        if is_error(status) {
            return Err(wsa_of_status(status));
        }
        if status == STATUS_BUFFER_OVERFLOW {
            // Windows reports a datagram that did not fit as pending, with `WSAEMSGSIZE` in the
            // result (`WSAGetOverlappedResult`): the request is complete, the status says so.
            return Ok(None);
        }
        Ok(Some((*ov).internal_high))
    }
}

unsafe fn finish_wsa(r: Result<Option<usize>, u32>, sent: *mut u32) -> i32 {
    match r {
        Ok(Some(n)) => {
            if !sent.is_null() {
                // SAFETY: the caller's count.
                unsafe { *sent = n as u32 };
            }
            0
        }
        Ok(None) => fail(WSA_IO_PENDING),
        Err(e) => fail(e),
    }
}

/// `WSASend` / `WSASendTo`'s work.
#[allow(clippy::too_many_arguments)]
unsafe fn wsa_send(
    s: Socket,
    bufs: *const WsaBuf,
    n: u32,
    sent: *mut u32,
    flags: u32,
    to: Option<&[u8]>,
    ov: *mut Overlapped,
    routine: Option<CompletionRoutine>,
) -> i32 {
    if n == 0 {
        return fail(WSAEINVAL);
    }
    if sent.is_null() && ov.is_null() {
        return fail(WSAEFAULT);
    }
    let bufs = match buffers(bufs, n).and_then(|b| check_send_flags(flags as i32).map(|()| b)) {
        Ok(b) => b,
        Err(e) => return fail(e),
    };
    if !ov.is_null() && bufs.len() == 1 {
        let req = match send_req(proto::FLAG_OVERLAPPED, bufs[0].buf, bufs[0].len as usize, to) {
            Ok(r) => r,
            Err(e) => return fail(e),
        };
        // SAFETY: the caller's OVERLAPPED.
        let r = unsafe { overlapped(s, proto::SEND, &req.encode(), &mut [], ov, routine) };
        if matches!(r, Ok(None)) {
            // Pending: FD_WRITE is recorded when sending is possible again.
            crate::events::after_send_blocked(s);
        }
        // SAFETY: the caller's count.
        return unsafe { finish_wsa(r, sent) };
    }
    let mut total = 0usize;
    for b in bufs {
        match do_send(s, b.buf, b.len as usize, flags as i32, to) {
            Ok(k) => {
                total += k;
                if k < b.len as usize {
                    break;
                }
            }
            Err(_) if total > 0 => break,
            Err(e) => return fail(e),
        }
    }
    if !ov.is_null() {
        // SAFETY: the caller's OVERLAPPED.
        unsafe { complete_now(ov, routine, total) };
    }
    // SAFETY: the caller's count.
    unsafe { finish_wsa(Ok(Some(total)), sent) }
}

/// `WSASend`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn WSASend(
    s: Socket,
    bufs: *const WsaBuf,
    n: u32,
    sent: *mut u32,
    flags: u32,
    ov: *mut Overlapped,
    routine: Option<CompletionRoutine>,
) -> i32 {
    // SAFETY: as documented.
    unsafe { wsa_send(s, bufs, n, sent, flags, None, ov, routine) }
}

/// `WSASendTo`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn WSASendTo(
    s: Socket,
    bufs: *const WsaBuf,
    n: u32,
    sent: *mut u32,
    flags: u32,
    to: *const u8,
    tolen: i32,
    ov: *mut Overlapped,
    routine: Option<CompletionRoutine>,
) -> i32 {
    let dest = if to.is_null() {
        None
    } else {
        // SAFETY: the caller's address.
        match unsafe { sockaddr_in(to, tolen) } {
            Ok(d) => Some(d),
            Err(e) => return fail(e),
        }
    };
    // SAFETY: as documented.
    unsafe { wsa_send(s, bufs, n, sent, flags, dest, ov, routine) }
}

/// `WSARecv` / `WSARecvFrom`'s work.
#[allow(clippy::too_many_arguments)]
unsafe fn wsa_recv(
    s: Socket,
    bufs: *const WsaBuf,
    n: u32,
    received: *mut u32,
    flags: *mut u32,
    from: *mut u8,
    fromlen: *mut i32,
    ov: *mut Overlapped,
    routine: Option<CompletionRoutine>,
) -> i32 {
    let in_flags = if flags.is_null() || (!from.is_null() && fromlen.is_null()) {
        return fail(WSAEFAULT);
    } else {
        // SAFETY: the caller's flags.
        unsafe { *flags }
    };
    let (bufs, f) = match buffers(bufs, n).and_then(|b| recv_flags(in_flags as i32).map(|f| (b, f))) {
        Ok(v) => v,
        Err(e) => return fail(e),
    };
    // SAFETY: the caller's flags: no MSG_PARTIAL on Poly.
    unsafe { *flags = 0 };
    if !ov.is_null() && bufs.len() == 1 && from.is_null() {
        let req =
            proto::RecvReq { flags: f | proto::FLAG_OVERLAPPED, buf: bufs[0].buf as u64, len: u64::from(bufs[0].len) };
        let mut out = [0u8; proto::RecvReply::SIZE];
        // SAFETY: the caller's OVERLAPPED.
        return unsafe { finish_wsa(overlapped(s, proto::RECV, &req.encode(), &mut out, ov, routine), received) };
    }
    // Synchronously: into the one buffer, or a temporary one scattered.
    let total_len: usize = bufs.iter().map(|b| b.len as usize).sum();
    let r = if bufs.len() == 1 {
        do_recv(s, bufs[0].buf, total_len, f)
    } else {
        let mut tmp: Vec<u8> = alloc::vec![0u8; total_len];
        do_recv(s, tmp.as_mut_ptr(), total_len, f).map(|(got, reply)| {
            let mut at = 0;
            for b in bufs {
                let k = (b.len as usize).min(got - at);
                // SAFETY: the caller's buffer of `b.len` bytes.
                unsafe { core::ptr::copy_nonoverlapping(tmp.as_ptr().add(at), b.buf, k) };
                at += k;
            }
            (got, reply)
        })
    };
    let (got, reply) = match r {
        Ok(v) => v,
        Err(e) => return fail(e),
    };
    if reply.from_len > 0
        // SAFETY: the caller's buffer and length.
        && let Err(e) = unsafe { sockaddr_out(&reply.from[..reply.from_len as usize], from, fromlen) }
    {
        return fail(e);
    }
    if !ov.is_null() {
        // SAFETY: the caller's OVERLAPPED.
        unsafe { complete_now(ov, routine, got) };
    }
    // SAFETY: the caller's count.
    unsafe { finish_wsa(Ok(Some(got)), received) }
}

/// `WSARecv`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn WSARecv(
    s: Socket,
    bufs: *const WsaBuf,
    n: u32,
    received: *mut u32,
    flags: *mut u32,
    ov: *mut Overlapped,
    routine: Option<CompletionRoutine>,
) -> i32 {
    // SAFETY: as documented.
    unsafe { wsa_recv(s, bufs, n, received, flags, core::ptr::null_mut(), core::ptr::null_mut(), ov, routine) }
}

/// `WSARecvFrom`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn WSARecvFrom(
    s: Socket,
    bufs: *const WsaBuf,
    n: u32,
    received: *mut u32,
    flags: *mut u32,
    from: *mut u8,
    fromlen: *mut i32,
    ov: *mut Overlapped,
    routine: Option<CompletionRoutine>,
) -> i32 {
    // SAFETY: as documented.
    unsafe { wsa_recv(s, bufs, n, received, flags, from, fromlen, ov, routine) }
}

/// `WSAGetOverlappedResult` (Learn): `WSA_IO_INCOMPLETE` while pending
/// unless `wait`, which waits on the event (or the socket).
#[unsafe(no_mangle)]
pub unsafe extern "system" fn WSAGetOverlappedResult(
    s: Socket,
    ov: *mut Overlapped,
    transferred: *mut u32,
    wait: i32,
    flags: *mut u32,
) -> i32 {
    if ov.is_null() || transferred.is_null() || flags.is_null() {
        set_error(WSAEFAULT);
        return 0;
    }
    if afd::info(handle(s)).is_none() {
        // A socket that was closed has no result to ask for.
        set_error(WSAENOTSOCK);
        return 0;
    }
    // SAFETY: the caller's OVERLAPPED and outputs.
    unsafe {
        if (*ov).internal as u32 == STATUS_PENDING {
            if wait == 0 {
                set_error(WSA_IO_INCOMPLETE);
                return 0;
            }
            let h = if (*ov).event != 0 { (*ov).event } else { handle(s) };
            while core::ptr::read_volatile(&(*ov).internal) as u32 == STATUS_PENDING {
                crate::WaitForSingleObjectEx(h, u32::MAX, 0);
            }
        }
        let status = (*ov).internal as u32;
        *transferred = (*ov).internal_high as u32;
        if is_error(status) {
            set_error(wsa_of_status(status));
            return 0;
        }
        if status == STATUS_BUFFER_OVERFLOW {
            set_error(WSAEMSGSIZE);
            return 0;
        }
        *flags = 0;
    }
    1
}

// ----- select and WSAPoll

/// Wait for `entries` (handle, device interest): their `revents`, or the
/// WSA error. `timeout_ms` negative waits for ever.
pub(crate) fn poll_handles(entries: &[(u64, u32)], timeout_ms: i64) -> Result<Vec<u32>, u32> {
    check_started()?;
    let h = afd::control().map_err(|_| WSAENETDOWN)?;
    let req = proto::PollReq { timeout_ms, count: entries.len() as u32 }.encode(entries);
    let mut out = alloc::vec![0u8; entries.len() * 4];
    let (status, _) = afd::ioctl(h, proto::POLL, &req, &mut out);
    if is_error(status) {
        return Err(wsa_of_status(status));
    }
    Ok(out.chunks_exact(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect())
}

/// An `fd_set`'s sockets (`u_int fd_count`, then `SOCKET fd_array[]` at
/// 8 on x64).
unsafe fn fd_list(set: *const u8) -> Vec<Socket> {
    if set.is_null() {
        return Vec::new();
    }
    // SAFETY: the caller's fd_set, as long as its count says.
    unsafe {
        let n = core::ptr::read_unaligned(set.cast::<u32>()) as usize;
        (0..n).map(|i| core::ptr::read_unaligned(set.add(8 + 8 * i).cast::<usize>())).collect()
    }
}

unsafe fn fd_store(set: *mut u8, socks: &[Socket]) {
    if set.is_null() {
        return;
    }
    // SAFETY: the caller's fd_set held at least as many entries.
    unsafe {
        core::ptr::write_unaligned(set.cast::<u32>(), socks.len() as u32);
        for (i, s) in socks.iter().enumerate() {
            core::ptr::write_unaligned(set.add(8 + 8 * i).cast::<usize>(), *s);
        }
    }
}

/// `select` (Learn): `nfds` is ignored; the sets are rewritten to the
/// sockets that are ready; the count of ready entries in all three sets
/// is returned. No socket at all is `WSAEINVAL`; an entry that is not a
/// socket `WSAENOTSOCK`. `timeout` null waits for ever.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn select(
    _nfds: i32,
    readfds: *mut u8,
    writefds: *mut u8,
    exceptfds: *mut u8,
    timeout: *const i32,
) -> i32 {
    // SAFETY: the caller's sets.
    let (r, w, e) = unsafe { (fd_list(readfds), fd_list(writefds), fd_list(exceptfds)) };
    let mut all: Vec<Socket> = Vec::new();
    for s in r.iter().chain(&w).chain(&e) {
        if !all.contains(s) {
            all.push(*s);
        }
    }
    if all.is_empty() {
        return fail(WSAEINVAL);
    }
    let ms = if timeout.is_null() {
        -1
    } else {
        // SAFETY: the caller's `timeval` (two `long`s).
        let (sec, usec) = unsafe { (*timeout, *timeout.add(1)) };
        if sec < 0 || usec < 0 {
            return fail(WSAEINVAL);
        }
        i64::from(sec) * 1000 + (i64::from(usec) + 999) / 1000
    };
    let entries: Vec<(u64, u32)> =
        all.iter().map(|s| (*s as u64, poll::select_interest(r.contains(s), w.contains(s), e.contains(s)))).collect();
    let revents = match poll_handles(&entries, ms) {
        Ok(v) => v,
        Err(err) => return fail(err),
    };
    if revents.iter().any(|&b| b & poll::nval() != 0) {
        return fail(WSAENOTSOCK);
    }
    let ready = |set: &[Socket], which: usize| -> Vec<Socket> {
        set.iter()
            .copied()
            .filter(|s| {
                let i = all.iter().position(|a| a == s).unwrap_or(0);
                let (rd, wr, ex) = poll::select_ready(revents[i]);
                [rd, wr, ex][which]
            })
            .collect()
    };
    let (rr, wr, er) = (ready(&r, 0), ready(&w, 1), ready(&e, 2));
    // SAFETY: the caller's sets, rewritten no longer than they were.
    unsafe {
        fd_store(readfds, &rr);
        fd_store(writefds, &wr);
        fd_store(exceptfds, &er);
    }
    (rr.len() + wr.len() + er.len()) as i32
}

/// `__WSAFDIsSet` (the `FD_ISSET` macro).
#[unsafe(no_mangle)]
pub unsafe extern "system" fn __WSAFDIsSet(s: Socket, set: *const u8) -> i32 {
    // SAFETY: the caller's set.
    i32::from(unsafe { fd_list(set) }.contains(&s))
}

/// `WSAPoll` (Learn): `WSAPOLLFD`s of 16 bytes (`SOCKET fd; SHORT events;
/// SHORT revents;`); a negative descriptor is skipped; returns how many
/// have `revents`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn WSAPoll(fds: *mut u8, n: u32, timeout: i32) -> i32 {
    if let Err(e) = check_started() {
        return fail(e);
    }
    if fds.is_null() && n > 0 {
        return fail(WSAEFAULT);
    }
    let mut entries = Vec::new();
    let mut map = Vec::new();
    let mut nval_first: Vec<usize> = Vec::new();
    for i in 0..n as usize {
        // SAFETY: the caller's array of `n` entries.
        let (fd, events) = unsafe {
            let p = fds.add(i * WSAPOLLFD_SIZE);
            core::ptr::write_unaligned(p.add(10).cast::<i16>(), 0);
            (core::ptr::read_unaligned(p.cast::<usize>()), core::ptr::read_unaligned(p.add(8).cast::<i16>()))
        };
        // INVALID_SOCKET is not a socket: `POLLNVAL`, and the call fails with `WSAENOTSOCK`
        // (the sheet's `invalid`), at once.
        if (fd as isize) < 0 {
            nval_first.push(i);
            continue;
        }
        match poll::wsapoll_interest(events) {
            Ok(ev) => {
                entries.push((fd as u64, ev));
                map.push((i, events));
            }
            Err(e) => return fail(e),
        }
    }
    if entries.is_empty() && nval_first.is_empty() {
        return fail(WSAEINVAL);
    }
    let mut invalid = !nval_first.is_empty();
    for &i in &nval_first {
        // SAFETY: the caller's entry.
        unsafe { core::ptr::write_unaligned(fds.add(i * WSAPOLLFD_SIZE + 10).cast::<i16>(), POLLNVAL) };
    }
    // An entry that is no socket ends the call at once.
    let revents = if entries.is_empty() {
        Vec::new()
    } else {
        match poll_handles(&entries, if invalid { 0 } else { i64::from(timeout) }) {
            Ok(v) => v,
            Err(e) => return fail(e),
        }
    };
    let mut count = 0;
    for ((i, events), dev) in map.into_iter().zip(revents) {
        let r = poll::wsapoll_revents(events, dev);
        if r != 0 {
            count += 1;
        }
        invalid |= r & POLLNVAL != 0;
        // SAFETY: the caller's entry.
        unsafe { core::ptr::write_unaligned(fds.add(i * WSAPOLLFD_SIZE + 10).cast::<i16>(), r) };
    }
    if invalid {
        // Learn ("WSAPoll"): a descriptor that is not a socket fails the call, `revents` says which.
        return fail(WSAENOTSOCK);
    }
    count
}

// ----- events (Learn: "WSACreateEvent" ...: Win32 events)

/// `WSACreateEvent`: a manual-reset event, not signalled.
#[unsafe(no_mangle)]
pub extern "system" fn WSACreateEvent() -> Handle {
    // SAFETY: no preconditions.
    let h = unsafe { crate::CreateEventW(core::ptr::null(), 1, 0, core::ptr::null()) };
    if h == 0 {
        set_error(WSA_NOT_ENOUGH_MEMORY);
    }
    h
}

/// `WSACloseEvent`.
#[unsafe(no_mangle)]
pub extern "system" fn WSACloseEvent(h: Handle) -> i32 {
    // SAFETY: no memory preconditions.
    let ok = unsafe { crate::CloseHandle(h) };
    if ok == 0 {
        set_error(WSA_INVALID_HANDLE);
    }
    ok
}

/// `WSASetEvent`.
#[unsafe(no_mangle)]
pub extern "system" fn WSASetEvent(h: Handle) -> i32 {
    // SAFETY: no memory preconditions.
    let ok = unsafe { crate::SetEvent(h) };
    if ok == 0 {
        set_error(WSA_INVALID_HANDLE);
    }
    ok
}

/// `WSAResetEvent`.
#[unsafe(no_mangle)]
pub extern "system" fn WSAResetEvent(h: Handle) -> i32 {
    // SAFETY: no memory preconditions.
    let ok = unsafe { crate::ResetEvent(h) };
    if ok == 0 {
        set_error(WSA_INVALID_HANDLE);
    }
    ok
}

/// `WSAWaitForMultipleEvents`: `WaitForMultipleObjectsEx`, whose results
/// are the `WSA_WAIT_*` values (`winsock2.h` defines them so).
#[unsafe(no_mangle)]
pub unsafe extern "system" fn WSAWaitForMultipleEvents(
    n: u32,
    events: *const Handle,
    all: i32,
    ms: u32,
    alertable: i32,
) -> u32 {
    // SAFETY: the caller's array of `n` handles.
    unsafe { crate::WaitForMultipleObjectsEx(n, events, all, ms, alertable) }
}
