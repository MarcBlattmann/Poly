//! Runtime support for `dlopen`, `dlsym`, `dladdr`, and `dlerror` (ADR 0258).
//!
//! Pure `#![no_std]` logic: flag constants, `Dl_info` layout, single-read
//! error buffer with the exact macOS message formats recorded in
//! `specs/macos/libdyld.dylib/{dlopen,dlsym,dladdr}.yaml`, and a minimal
//! Mach-O 64-bit reader for in-memory loaded images (export trie walk with
//! `LC_SYMTAB` fallback, nearest-symbol lookup, segment range check, and
//! `LC_REEXPORT_DYLIB` iteration).

use core::ffi::c_void;
use core::fmt::{self, Write};

// ---- dlopen mode flags ----

pub const RTLD_LAZY: i32 = 1;
pub const RTLD_NOW: i32 = 2;
pub const RTLD_LOCAL: i32 = 4;
pub const RTLD_GLOBAL: i32 = 8;
pub const RTLD_FIRST: i32 = 0x100;

// ---- dlsym special handles ----

pub const RTLD_NEXT: usize = -1isize as usize;
pub const RTLD_DEFAULT: usize = -2isize as usize;
pub const RTLD_SELF: usize = -3isize as usize;
pub const RTLD_MAIN_ONLY: usize = -5isize as usize;

/// Darwin's `Dl_info` (`<dlfcn.h>`): 32 bytes on 64-bit targets.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct DlInfo {
    pub dli_fname: *const u8,
    pub dli_fbase: *const c_void,
    pub dli_sname: *const u8,
    pub dli_saddr: *const c_void,
}

#[cfg(target_pointer_width = "64")]
const _: () = assert!(core::mem::size_of::<DlInfo>() == 32);

impl Default for DlInfo {
    fn default() -> Self {
        Self::empty()
    }
}

impl DlInfo {
    pub const fn empty() -> Self {
        Self {
            dli_fname: core::ptr::null(),
            dli_fbase: core::ptr::null(),
            dli_sname: core::ptr::null(),
            dli_saddr: core::ptr::null(),
        }
    }
}

// ---- dlerror buffer ----

const ERR_BUF_LEN: usize = 1024;

/// Fixed-size buffer storing the last `dlerror()` message.
///
/// Follows the contract in `dlopen.yaml` and `dlsym.yaml`:
/// - `take()` returns `NULL` before any failure.
/// - `take()` returns the message once, then clears it so the next `take()`
///   returns `NULL`.
/// - `clear()` clears an unread message (e.g. on a successful call).
/// - `set()` / `set_fmt()` replaces any unread previous message.
#[derive(Debug)]
pub struct ErrorBuf {
    buf: [u8; ERR_BUF_LEN],
    len: usize,
    unread: bool,
}

impl Default for ErrorBuf {
    fn default() -> Self {
        Self::new()
    }
}

impl ErrorBuf {
    pub const fn new() -> Self {
        Self { buf: [0; ERR_BUF_LEN], len: 0, unread: false }
    }

    /// Replace the stored error with `msg` (truncated to fit with a NUL).
    pub fn set(&mut self, msg: &str) {
        let bytes = msg.as_bytes();
        let n = bytes.len().min(ERR_BUF_LEN - 1);
        self.buf[..n].copy_from_slice(&bytes[..n]);
        self.buf[n] = 0;
        self.len = n;
        self.unread = true;
    }

    /// Format a message directly into the buffer (truncating if needed).
    pub fn set_fmt(&mut self, args: fmt::Arguments<'_>) {
        self.len = 0;
        let mut w = BufWriter { buf: &mut self.buf, len: &mut self.len };
        let _ = w.write_fmt(args);
        self.buf[self.len] = 0;
        self.unread = true;
    }

    /// Clear any unread message.
    pub fn clear(&mut self) {
        self.buf[0] = 0;
        self.len = 0;
        self.unread = false;
    }

    /// Return a pointer to the NUL-terminated error message once, then clear
    /// the unread flag. Returns `NULL` if there is no unread message.
    ///
    /// The returned pointer remains valid until the next `set`, `set_fmt`, or
    /// `clear` call on this buffer.
    pub fn take(&mut self) -> *const u8 {
        if !self.unread {
            return core::ptr::null();
        }
        self.unread = false;
        self.buf.as_ptr()
    }

    /// Whether there is an unread error message waiting.
    pub fn has_error(&self) -> bool {
        self.unread
    }

    /// Current stored bytes (without the trailing NUL).
    pub fn as_bytes(&self) -> &[u8] {
        &self.buf[..self.len]
    }
}

struct BufWriter<'a> {
    buf: &'a mut [u8; ERR_BUF_LEN],
    len: &'a mut usize,
}

impl Write for BufWriter<'_> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        let avail = (ERR_BUF_LEN - 1).saturating_sub(*self.len);
        let bytes = s.as_bytes();
        let n = bytes.len().min(avail);
        self.buf[*self.len..*self.len + n].copy_from_slice(&bytes[..n]);
        *self.len += n;
        Ok(())
    }
}

// ---- Exact macOS error message formatting ----

const CRYPTEX_OS_PREFIX: &str = "/System/Volumes/Preboot/Cryptexes/OS";
const CRYPTEX_ROSETTA_PREFIX: &str = "/System/Volumes/Preboot/Cryptexes/Rosetta";

/// Format: `dlopen(<path>, 0x<mode:04X>): no LC_RPATH's found`.
pub fn format_dlopen_no_rpath(buf: &mut ErrorBuf, path: &str, mode: i32) {
    buf.set_fmt(format_args!("dlopen({path}, 0x{:04X}): no LC_RPATH's found", mode as u32));
}

/// Format: `dlopen(<path>, 0x<mode:04X>): tried: '<p1>' (<r1>), '<p2>' (<r2>)`.
pub fn format_dlopen_tried(buf: &mut ErrorBuf, path: &str, mode: i32, tries: &[(&str, &str)]) {
    buf.len = 0;
    let mut w = BufWriter { buf: &mut buf.buf, len: &mut buf.len };
    let _ = write!(w, "dlopen({path}, 0x{:04X}): tried:", mode as u32);
    for (i, (place, reason)) in tries.iter().enumerate() {
        let sep = if i == 0 { " " } else { ", " };
        let _ = write!(w, "{sep}'{place}' ({reason})");
    }
    buf.buf[buf.len] = 0;
    buf.unread = true;
}

/// Format an `@executable_path/` failure message.
pub fn format_dlopen_executable_path(buf: &mut ErrorBuf, path: &str, mode: i32, exe_dir: &str, reason: &str) {
    let suffix = path.strip_prefix("@executable_path/").unwrap_or(path);
    buf.set_fmt(format_args!("dlopen({path}, 0x{:04X}): tried: '{exe_dir}/{suffix}' ({reason})", mode as u32));
}

/// Format a standard `dlopen` failure `tried:` list matching `dlopen.yaml`.
///
/// - `@rpath/...` delegates to [`format_dlopen_no_rpath`].
/// - `@executable_path/...` delegates to [`format_dlopen_executable_path`] when
///   `exe_dir` is provided.
/// - Absolute paths list the path, the Cryptexes prefix(es) (Rosetta first when
///   `include_rosetta` is true), and the path again.
/// - Relative/bare names list the name, `Cryptexes/OS` concatenated directly
///   (no slash), `/usr/lib/<name>` with `<reason>, not in dyld cache`, and the
///   name again. Paths starting with `./` also include `<cwd>/<rest>` (and its
///   Cryptexes prefix) when `cwd` is provided.
pub fn format_dlopen_not_found(
    buf: &mut ErrorBuf,
    path: &str,
    mode: i32,
    cwd: Option<&str>,
    exe_dir: Option<&str>,
    include_rosetta: bool,
    reason: &str,
) {
    if path.starts_with("@rpath/") {
        format_dlopen_no_rpath(buf, path, mode);
        return;
    }
    if path.starts_with("@executable_path/")
        && let Some(dir) = exe_dir
    {
        format_dlopen_executable_path(buf, path, mode, dir, reason);
        return;
    }

    buf.len = 0;
    let mut w = BufWriter { buf: &mut buf.buf, len: &mut buf.len };
    let _ = write!(w, "dlopen({path}, 0x{:04X}): tried: ", mode as u32);

    if path.starts_with('/') {
        let _ = write!(w, "'{path}' ({reason})");
        if include_rosetta {
            let _ = write!(w, ", '{CRYPTEX_ROSETTA_PREFIX}{path}' ({reason})");
        }
        let _ = write!(w, ", '{CRYPTEX_OS_PREFIX}{path}' ({reason}), '{path}' ({reason})");
    } else {
        let _ = write!(w, "'{path}' ({reason})");
        if include_rosetta {
            let _ = write!(w, ", '{CRYPTEX_ROSETTA_PREFIX}{path}' ({reason})");
        }
        let _ = write!(w, ", '{CRYPTEX_OS_PREFIX}{path}' ({reason})");
        if let Some(rest) = path.strip_prefix("./")
            && let Some(dir) = cwd
        {
            let _ = write!(w, ", '{dir}/{rest}' ({reason})");
            if include_rosetta {
                let _ = write!(w, ", '{CRYPTEX_ROSETTA_PREFIX}{dir}/{rest}' ({reason})");
            }
            let _ = write!(w, ", '{CRYPTEX_OS_PREFIX}{dir}/{rest}' ({reason})");
        }
        let _ = write!(w, ", '/usr/lib/{path}' ({reason}, not in dyld cache), '{path}' ({reason})");
    }

    buf.buf[buf.len] = 0;
    buf.unread = true;
}

fn special_handle_name(handle: usize) -> Option<&'static str> {
    match handle {
        RTLD_NEXT => Some("RTLD_NEXT"),
        RTLD_DEFAULT => Some("RTLD_DEFAULT"),
        RTLD_SELF => Some("RTLD_SELF"),
        RTLD_MAIN_ONLY => Some("RTLD_MAIN_ONLY"),
        _ => None,
    }
}

/// Format a `dlsym` symbol-not-found message matching `dlsym.yaml`.
pub fn format_dlsym_not_found(buf: &mut ErrorBuf, handle: usize, name: &str) {
    if let Some(special) = special_handle_name(handle) {
        buf.set_fmt(format_args!("dlsym({special}, {name}): symbol not found"));
    } else {
        buf.set_fmt(format_args!("dlsym(0x{handle:x}, {name}): symbol not found"));
    }
}

/// Format a `dlsym` invalid-handle message matching `dlsym.yaml`.
pub fn format_dlsym_invalid_handle(buf: &mut ErrorBuf, handle: usize, name: &str) {
    buf.set_fmt(format_args!("dlsym(0x{handle:x}, {name}): invalid handle"));
}

// ---- Clean-room Mach-O 64-bit parser ----

pub const MH_MAGIC_64: u32 = 0xfeed_facf;

pub const LC_REQ_DYLD: u32 = 0x8000_0000;
pub const LC_SYMTAB: u32 = 0x02;
pub const LC_SEGMENT_64: u32 = 0x19;
pub const LC_REEXPORT_DYLIB: u32 = 0x1f | LC_REQ_DYLD;
pub const LC_DYLD_INFO: u32 = 0x22;
pub const LC_DYLD_INFO_ONLY: u32 = 0x22 | LC_REQ_DYLD;
pub const LC_DYLD_EXPORTS_TRIE: u32 = 0x33 | LC_REQ_DYLD;

const N_STAB: u8 = 0xe0;
const N_TYPE: u8 = 0x0e;
const N_UNDF: u8 = 0x00;
const N_ABS: u8 = 0x02;
const N_SECT: u8 = 0x0e;
const N_EXT: u8 = 0x01;

const EXPORT_SYMBOL_FLAGS_KIND_MASK: u64 = 0x03;
const EXPORT_SYMBOL_FLAGS_KIND_ABSOLUTE: u64 = 0x02;
const EXPORT_SYMBOL_FLAGS_REEXPORT: u64 = 0x08;
const EXPORT_SYMBOL_FLAGS_STUB_AND_RESOLVER: u64 = 0x10;

#[repr(C)]
#[derive(Clone, Copy, Debug)]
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

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct LoadCommand {
    pub cmd: u32,
    pub cmdsize: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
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

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct SymtabCommand {
    pub cmd: u32,
    pub cmdsize: u32,
    pub symoff: u32,
    pub nsyms: u32,
    pub stroff: u32,
    pub strsize: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct Nlist64 {
    pub n_strx: u32,
    pub n_type: u8,
    pub n_sect: u8,
    pub n_desc: u16,
    pub n_value: u64,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct DyldInfoCommand {
    pub cmd: u32,
    pub cmdsize: u32,
    pub rebase_off: u32,
    pub rebase_size: u32,
    pub bind_off: u32,
    pub bind_size: u32,
    pub weak_bind_off: u32,
    pub weak_bind_size: u32,
    pub lazy_bind_off: u32,
    pub lazy_bind_size: u32,
    pub export_off: u32,
    pub export_size: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct LinkeditDataCommand {
    pub cmd: u32,
    pub cmdsize: u32,
    pub dataoff: u32,
    pub datasize: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct DylibCommand {
    pub cmd: u32,
    pub cmdsize: u32,
    pub name_offset: u32,
    pub timestamp: u32,
    pub current_version: u32,
    pub compatibility_version: u32,
}

/// Result of [`find_address`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SymbolHit {
    /// NUL-terminated symbol name inside the image's string table, with a
    /// single leading `_` stripped when present.
    pub name: *const u8,
    /// Runtime address of the symbol.
    pub addr: usize,
}

/// Read an unaligned `T` at `ptr`.
///
/// # Safety
/// `ptr` must point to at least `size_of::<T>()` readable bytes.
unsafe fn read_unaligned<T: Copy>(ptr: *const u8) -> T {
    // SAFETY: caller guarantees readability.
    unsafe { ptr.cast::<T>().read_unaligned() }
}

/// Check that `header` is a valid 64-bit Mach-O header and return it.
///
/// # Safety
/// If non-null, `header` must point to a readable `MachHeader64` followed by
/// `sizeofcmds` readable load-command bytes.
unsafe fn parse_header(header: *const u8) -> Option<MachHeader64> {
    if header.is_null() {
        return None;
    }
    // SAFETY: caller's contract.
    let mh = unsafe { read_unaligned::<MachHeader64>(header) };
    if mh.magic != MH_MAGIC_64 {
        return None;
    }
    Some(mh)
}

/// Compute `vmaddr + slide` wrapping for 64-bit addresses.
#[inline]
fn apply_slide(vmaddr: u64, slide: isize) -> usize {
    vmaddr.wrapping_add(slide as i64 as u64) as usize
}

/// Check whether `name` begins with `__LINKEDIT\0` (or exact 10 bytes followed by zeros).
fn is_linkedit(segname: &[u8; 16]) -> bool {
    const TAG: &[u8] = b"__LINKEDIT";
    &segname[..TAG.len()] == TAG && segname[TAG.len()] == 0
}

/// Return the base address for `__LINKEDIT` file offsets in memory:
/// `(linkedit.vmaddr + slide) - linkedit.fileoff`.
///
/// # Safety
/// `header` must point to a valid loaded 64-bit Mach-O image.
unsafe fn linkedit_base(header: *const u8, slide: isize) -> Option<usize> {
    // SAFETY: caller's contract.
    let mh = unsafe { parse_header(header)? };
    // SAFETY: load commands follow MachHeader64.
    let mut ptr = unsafe { header.add(core::mem::size_of::<MachHeader64>()) };
    let mut left = mh.sizeofcmds as usize;
    for _ in 0..mh.ncmds {
        if left < core::mem::size_of::<LoadCommand>() {
            break;
        }
        // SAFETY: `left` covers LoadCommand.
        let lc = unsafe { read_unaligned::<LoadCommand>(ptr) };
        let cmdsize = lc.cmdsize as usize;
        if cmdsize < core::mem::size_of::<LoadCommand>() || cmdsize > left {
            break;
        }
        if lc.cmd == LC_SEGMENT_64 && cmdsize >= core::mem::size_of::<SegmentCommand64>() {
            // SAFETY: `cmdsize` covers SegmentCommand64.
            let seg = unsafe { read_unaligned::<SegmentCommand64>(ptr) };
            if is_linkedit(&seg.segname) {
                let seg_addr = apply_slide(seg.vmaddr, slide);
                return Some(seg_addr.wrapping_sub(seg.fileoff as usize));
            }
        }
        // SAFETY: `cmdsize <= left`.
        ptr = unsafe { ptr.add(cmdsize) };
        left -= cmdsize;
    }
    None
}

/// Read an unsigned LEB128 integer from `data` starting at `*pos`.
fn read_uleb128(data: &[u8], pos: &mut usize) -> Option<u64> {
    let mut result: u64 = 0;
    let mut shift: u32 = 0;
    loop {
        let byte = *data.get(*pos)?;
        *pos += 1;
        let low = u64::from(byte & 0x7f);
        if shift >= 64 || (shift == 63 && low > 1) {
            return None;
        }
        result |= low << shift;
        if byte & 0x80 == 0 {
            return Some(result);
        }
        shift += 7;
    }
}

/// Check whether `addr` falls inside any mapped (non-`__PAGEZERO`) `LC_SEGMENT_64`.
///
/// # Safety
/// `header` must be null or point to a valid loaded 64-bit Mach-O image.
pub unsafe fn image_contains(header: *const u8, slide: isize, addr: usize) -> bool {
    // SAFETY: caller's contract.
    let Some(mh) = (unsafe { parse_header(header) }) else {
        return false;
    };
    // SAFETY: load commands follow MachHeader64.
    let mut ptr = unsafe { header.add(core::mem::size_of::<MachHeader64>()) };
    let mut left = mh.sizeofcmds as usize;
    for _ in 0..mh.ncmds {
        if left < core::mem::size_of::<LoadCommand>() {
            break;
        }
        // SAFETY: `left` covers LoadCommand.
        let lc = unsafe { read_unaligned::<LoadCommand>(ptr) };
        let cmdsize = lc.cmdsize as usize;
        if cmdsize < core::mem::size_of::<LoadCommand>() || cmdsize > left {
            break;
        }
        if lc.cmd == LC_SEGMENT_64 && cmdsize >= core::mem::size_of::<SegmentCommand64>() {
            // SAFETY: `cmdsize` covers SegmentCommand64.
            let seg = unsafe { read_unaligned::<SegmentCommand64>(ptr) };
            // Skip `__PAGEZERO` and unmapped guard segments.
            if seg.vmsize > 0 && (seg.maxprot != 0 || seg.initprot != 0) {
                let start = apply_slide(seg.vmaddr, slide);
                if let Some(end) = start.checked_add(seg.vmsize as usize)
                    && addr >= start
                    && addr < end
                {
                    return true;
                }
            }
        }
        // SAFETY: `cmdsize <= left`.
        ptr = unsafe { ptr.add(cmdsize) };
        left -= cmdsize;
    }
    false
}

/// Match a C symbol name (without leading `_`) against a NUL-terminated Mach-O
/// symbol name (which has a leading `_`).
fn matches_c_symbol(macho_sym: &[u8], sym_no_underscore: &[u8]) -> bool {
    macho_sym.first() == Some(&b'_') && &macho_sym[1..] == sym_no_underscore
}

/// Walk a Mach-O export trie looking for `_<sym_no_underscore>`.
fn walk_export_trie(trie: &[u8], sym_no_underscore: &[u8], header_addr: usize) -> Option<usize> {
    if trie.is_empty() {
        return None;
    }
    let mut node_off: usize = 0;
    let mut target_pos: usize = 0;
    let mut need_underscore = true;
    // Guard against malformed cyclic tries.
    for _ in 0..=sym_no_underscore.len().saturating_add(4) {
        if node_off >= trie.len() {
            return None;
        }
        let mut pos = node_off;
        let terminal_size = read_uleb128(trie, &mut pos)? as usize;
        let matched = !need_underscore && target_pos == sym_no_underscore.len();
        if matched && terminal_size != 0 {
            let term_end = pos.checked_add(terminal_size)?;
            if term_end > trie.len() {
                return None;
            }
            let flags = read_uleb128(trie, &mut pos)?;
            if flags & EXPORT_SYMBOL_FLAGS_REEXPORT != 0 {
                return None;
            }
            if flags & EXPORT_SYMBOL_FLAGS_STUB_AND_RESOLVER != 0 {
                let stub_off = read_uleb128(trie, &mut pos)? as usize;
                return Some(header_addr.wrapping_add(stub_off));
            }
            let sym_off = read_uleb128(trie, &mut pos)? as usize;
            if (flags & EXPORT_SYMBOL_FLAGS_KIND_MASK) == EXPORT_SYMBOL_FLAGS_KIND_ABSOLUTE {
                return Some(sym_off);
            }
            return Some(header_addr.wrapping_add(sym_off));
        }
        // Advance past terminal info to child list.
        pos = pos.checked_add(terminal_size)?;
        let child_count = *trie.get(pos)?;
        pos += 1;

        let mut found_child = None;
        for _ in 0..child_count {
            let edge_start = pos;
            while *trie.get(pos)? != 0 {
                pos += 1;
            }
            let edge = &trie[edge_start..pos];
            pos += 1; // skip NUL
            let next_off = read_uleb128(trie, &mut pos)? as usize;

            if found_child.is_none() && !edge.is_empty() {
                let mut e_idx = 0;
                let mut tmp_need = need_underscore;
                let mut tmp_pos = target_pos;
                let mut ok = true;
                while e_idx < edge.len() {
                    let expected = if tmp_need {
                        tmp_need = false;
                        b'_'
                    } else if let Some(&b) = sym_no_underscore.get(tmp_pos) {
                        tmp_pos += 1;
                        b
                    } else {
                        ok = false;
                        break;
                    };
                    if edge[e_idx] != expected {
                        ok = false;
                        break;
                    }
                    e_idx += 1;
                }
                if ok {
                    found_child = Some((next_off, tmp_need, tmp_pos));
                }
            }
        }
        let (next_off, next_need, next_pos) = found_child?;
        node_off = next_off;
        need_underscore = next_need;
        target_pos = next_pos;
    }
    None
}

/// Look up an exported symbol by its C name (without the leading `_`).
///
/// Walks the export trie (`LC_DYLD_EXPORTS_TRIE`, or `LC_DYLD_INFO_ONLY` /
/// `LC_DYLD_INFO`) first, then falls back to `LC_SYMTAB` external symbols.
///
/// # Safety
/// `header` must be null or point to a valid loaded 64-bit Mach-O image whose
/// `__LINKEDIT` segment is readable at `(vmaddr + slide)`.
pub unsafe fn lookup_export(header: *const u8, slide: isize, sym_name_no_underscore: &str) -> Option<usize> {
    // SAFETY: caller's contract.
    let mh = unsafe { parse_header(header)? };
    // SAFETY: caller's contract.
    let le_base = unsafe { linkedit_base(header, slide)? };
    let target = sym_name_no_underscore.as_bytes();

    let mut export_off: u32 = 0;
    let mut export_size: u32 = 0;
    let mut symtab: Option<SymtabCommand> = None;

    // SAFETY: load commands follow MachHeader64.
    let mut ptr = unsafe { header.add(core::mem::size_of::<MachHeader64>()) };
    let mut left = mh.sizeofcmds as usize;
    for _ in 0..mh.ncmds {
        if left < core::mem::size_of::<LoadCommand>() {
            break;
        }
        // SAFETY: `left` covers LoadCommand.
        let lc = unsafe { read_unaligned::<LoadCommand>(ptr) };
        let cmdsize = lc.cmdsize as usize;
        if cmdsize < core::mem::size_of::<LoadCommand>() || cmdsize > left {
            break;
        }
        match lc.cmd {
            LC_DYLD_EXPORTS_TRIE if cmdsize >= core::mem::size_of::<LinkeditDataCommand>() => {
                // SAFETY: `cmdsize` covers LinkeditDataCommand.
                let cmd = unsafe { read_unaligned::<LinkeditDataCommand>(ptr) };
                export_off = cmd.dataoff;
                export_size = cmd.datasize;
            }
            LC_DYLD_INFO | LC_DYLD_INFO_ONLY
                if export_size == 0 && cmdsize >= core::mem::size_of::<DyldInfoCommand>() =>
            {
                // SAFETY: `cmdsize` covers DyldInfoCommand.
                let cmd = unsafe { read_unaligned::<DyldInfoCommand>(ptr) };
                export_off = cmd.export_off;
                export_size = cmd.export_size;
            }
            LC_SYMTAB if cmdsize >= core::mem::size_of::<SymtabCommand>() => {
                // SAFETY: `cmdsize` covers SymtabCommand.
                symtab = Some(unsafe { read_unaligned::<SymtabCommand>(ptr) });
            }
            _ => {}
        }
        // SAFETY: `cmdsize <= left`.
        ptr = unsafe { ptr.add(cmdsize) };
        left -= cmdsize;
    }

    if export_size > 0 {
        let trie_ptr = le_base.wrapping_add(export_off as usize) as *const u8;
        // SAFETY: `export_off..export_off + export_size` lies inside mapped `__LINKEDIT`.
        let trie = unsafe { core::slice::from_raw_parts(trie_ptr, export_size as usize) };
        if let Some(addr) = walk_export_trie(trie, target, header as usize) {
            return Some(addr);
        }
    }

    // Fallback: LC_SYMTAB external defined symbols.
    let st = symtab?;
    let syms_ptr = le_base.wrapping_add(st.symoff as usize) as *const Nlist64;
    let strs_ptr = le_base.wrapping_add(st.stroff as usize) as *const u8;
    let strsize = st.strsize as usize;
    // SAFETY: `stroff..stroff + strsize` lies inside mapped `__LINKEDIT`.
    let strs = unsafe { core::slice::from_raw_parts(strs_ptr, strsize) };

    for i in 0..st.nsyms as usize {
        // SAFETY: `symoff` holds `nsyms` entries of `Nlist64`.
        let nl = unsafe { syms_ptr.add(i).read_unaligned() };
        if (nl.n_type & N_STAB) != 0 || (nl.n_type & N_EXT) == 0 {
            continue;
        }
        let kind = nl.n_type & N_TYPE;
        if kind != N_SECT && kind != N_ABS {
            continue;
        }
        let idx = nl.n_strx as usize;
        if idx >= strsize {
            continue;
        }
        let rest = &strs[idx..];
        let Some(nul) = rest.iter().position(|&b| b == 0) else {
            continue;
        };
        if matches_c_symbol(&rest[..nul], target) {
            let addr = if kind == N_ABS { nl.n_value as usize } else { apply_slide(nl.n_value, slide) };
            return Some(addr);
        }
    }
    None
}

/// Find the nearest symbol at or below `addr` in `header`'s `LC_SYMTAB`.
///
/// Considers both external and local non-stab defined symbols, matching the
/// behaviour recorded in `dladdr.yaml`. Strips one leading `_` from the
/// returned name pointer.
///
/// # Safety
/// `header` must be null or point to a valid loaded 64-bit Mach-O image whose
/// `__LINKEDIT` segment is readable at `(vmaddr + slide)`.
pub unsafe fn find_address(header: *const u8, slide: isize, addr: usize) -> Option<SymbolHit> {
    // SAFETY: caller's contract.
    let mh = unsafe { parse_header(header)? };
    // SAFETY: caller's contract.
    let le_base = unsafe { linkedit_base(header, slide)? };

    let mut symtab: Option<SymtabCommand> = None;
    // SAFETY: load commands follow MachHeader64.
    let mut ptr = unsafe { header.add(core::mem::size_of::<MachHeader64>()) };
    let mut left = mh.sizeofcmds as usize;
    for _ in 0..mh.ncmds {
        if left < core::mem::size_of::<LoadCommand>() {
            break;
        }
        // SAFETY: `left` covers LoadCommand.
        let lc = unsafe { read_unaligned::<LoadCommand>(ptr) };
        let cmdsize = lc.cmdsize as usize;
        if cmdsize < core::mem::size_of::<LoadCommand>() || cmdsize > left {
            break;
        }
        if lc.cmd == LC_SYMTAB && cmdsize >= core::mem::size_of::<SymtabCommand>() {
            // SAFETY: `cmdsize` covers SymtabCommand.
            symtab = Some(unsafe { read_unaligned::<SymtabCommand>(ptr) });
            break;
        }
        // SAFETY: `cmdsize <= left`.
        ptr = unsafe { ptr.add(cmdsize) };
        left -= cmdsize;
    }

    let st = symtab?;
    let syms_ptr = le_base.wrapping_add(st.symoff as usize) as *const Nlist64;
    let strs_ptr = le_base.wrapping_add(st.stroff as usize) as *const u8;
    let strsize = st.strsize as usize;
    // SAFETY: `stroff..stroff + strsize` lies inside mapped `__LINKEDIT`.
    let strs = unsafe { core::slice::from_raw_parts(strs_ptr, strsize) };

    let mut best: Option<SymbolHit> = None;
    for i in 0..st.nsyms as usize {
        // SAFETY: `symoff` holds `nsyms` entries of `Nlist64`.
        let nl = unsafe { syms_ptr.add(i).read_unaligned() };
        if (nl.n_type & N_STAB) != 0 {
            continue;
        }
        let kind = nl.n_type & N_TYPE;
        if kind == N_UNDF || (kind != N_SECT && kind != N_ABS) {
            continue;
        }
        let sym_addr = if kind == N_ABS { nl.n_value as usize } else { apply_slide(nl.n_value, slide) };
        if sym_addr > addr {
            continue;
        }
        let idx = nl.n_strx as usize;
        if idx == 0 || idx >= strsize {
            continue;
        }
        let rest = &strs[idx..];
        let Some(nul) = rest.iter().position(|&b| b == 0) else {
            continue;
        };
        if nul == 0 {
            continue;
        }
        let name_offset = if rest[0] == b'_' { idx + 1 } else { idx };
        if best.is_none_or(|b| sym_addr > b.addr) {
            // SAFETY: `name_offset <= idx + nul < strsize`.
            let name = unsafe { strs_ptr.add(name_offset) };
            best = Some(SymbolHit { name, addr: sym_addr });
        }
    }
    best
}

/// Iterator over `LC_REEXPORT_DYLIB` install names in a loaded Mach-O 64 image.
#[derive(Debug)]
pub struct ReexportIter<'a> {
    ptr: *const u8,
    cmds_left: u32,
    bytes_left: usize,
    _marker: core::marker::PhantomData<&'a [u8]>,
}

impl<'a> Iterator for ReexportIter<'a> {
    type Item = &'a [u8];

    fn next(&mut self) -> Option<Self::Item> {
        while self.cmds_left > 0 && self.bytes_left >= core::mem::size_of::<LoadCommand>() {
            // SAFETY: `bytes_left` covers LoadCommand and the iterator lifetime
            // is tied by the caller to the image memory.
            let lc = unsafe { read_unaligned::<LoadCommand>(self.ptr) };
            let cmdsize = lc.cmdsize as usize;
            if cmdsize < core::mem::size_of::<LoadCommand>() || cmdsize > self.bytes_left {
                self.cmds_left = 0;
                return None;
            }
            let cur = self.ptr;
            // SAFETY: `cmdsize <= self.bytes_left`.
            self.ptr = unsafe { self.ptr.add(cmdsize) };
            self.bytes_left -= cmdsize;
            self.cmds_left -= 1;

            if lc.cmd == LC_REEXPORT_DYLIB && cmdsize >= core::mem::size_of::<DylibCommand>() {
                // SAFETY: `cmdsize` covers DylibCommand.
                let dc = unsafe { read_unaligned::<DylibCommand>(cur) };
                let name_off = dc.name_offset as usize;
                if name_off < cmdsize {
                    // SAFETY: `name_off..cmdsize` lies inside this load command.
                    let slice = unsafe { core::slice::from_raw_parts(cur.add(name_off), cmdsize - name_off) };
                    let len = slice.iter().position(|&b| b == 0).unwrap_or(slice.len());
                    return Some(&slice[..len]);
                }
            }
        }
        None
    }
}

/// Iterate `LC_REEXPORT_DYLIB` install names in `header`.
///
/// # Safety
/// `header` must be null or point to a valid loaded 64-bit Mach-O image whose
/// header and load commands remain readable for lifetime `'a`.
pub unsafe fn reexports<'a>(header: *const u8) -> ReexportIter<'a> {
    // SAFETY: caller's contract.
    let Some(mh) = (unsafe { parse_header(header) }) else {
        return ReexportIter {
            ptr: core::ptr::null(),
            cmds_left: 0,
            bytes_left: 0,
            _marker: core::marker::PhantomData,
        };
    };
    ReexportIter {
        // SAFETY: load commands follow MachHeader64.
        ptr: unsafe { header.add(core::mem::size_of::<MachHeader64>()) },
        cmds_left: mh.ncmds,
        bytes_left: mh.sizeofcmds as usize,
        _marker: core::marker::PhantomData,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec::Vec;

    fn buf_str(b: &ErrorBuf) -> &str {
        core::str::from_utf8(b.as_bytes()).unwrap()
    }

    #[test]
    fn error_buf_lifecycle() {
        let mut e = ErrorBuf::new();
        assert!(!e.has_error());
        assert!(e.take().is_null());

        e.set("first error");
        assert!(e.has_error());
        let p = e.take();
        assert!(!p.is_null());
        // SAFETY: `p` points to a NUL-terminated buffer owned by `e`.
        let len = unsafe { crate::cstr::strlen(p) };
        // SAFETY: `len` bytes are valid UTF-8 inside `e`.
        assert_eq!(unsafe { core::slice::from_raw_parts(p, len) }, b"first error");
        assert!(!e.has_error());
        assert!(e.take().is_null());

        // Second failure replaces an unread first one.
        e.set("one");
        e.set("two");
        assert_eq!(buf_str(&e), "two");

        // Clearing drops an unread message.
        e.clear();
        assert!(e.take().is_null());
    }

    #[test]
    fn dlopen_message_formats() {
        let mut e = ErrorBuf::new();
        format_dlopen_no_rpath(&mut e, "@rpath/libx.dylib", RTLD_NOW);
        assert_eq!(buf_str(&e), "dlopen(@rpath/libx.dylib, 0x0002): no LC_RPATH's found");

        format_dlopen_executable_path(&mut e, "@executable_path/x", RTLD_LAZY | RTLD_LOCAL, "/tmp/app", "no such file");
        assert_eq!(buf_str(&e), "dlopen(@executable_path/x, 0x0005): tried: '/tmp/app/x' (no such file)");

        format_dlopen_not_found(&mut e, "/no/such.dylib", RTLD_NOW | RTLD_GLOBAL, None, None, true, "no such file");
        assert_eq!(
            buf_str(&e),
            "dlopen(/no/such.dylib, 0x000A): tried: '/no/such.dylib' (no such file), \
'/System/Volumes/Preboot/Cryptexes/Rosetta/no/such.dylib' (no such file), \
'/System/Volumes/Preboot/Cryptexes/OS/no/such.dylib' (no such file), \
'/no/such.dylib' (no such file)"
        );

        format_dlopen_not_found(&mut e, "foo.dylib", RTLD_NOW, None, None, false, "no such file");
        assert_eq!(
            buf_str(&e),
            "dlopen(foo.dylib, 0x0002): tried: 'foo.dylib' (no such file), \
'/System/Volumes/Preboot/Cryptexes/OSfoo.dylib' (no such file), \
'/usr/lib/foo.dylib' (no such file, not in dyld cache), \
'foo.dylib' (no such file)"
        );

        format_dlopen_not_found(&mut e, "./bar.dylib", RTLD_NOW, Some("/work"), None, false, "no such file");
        assert_eq!(
            buf_str(&e),
            "dlopen(./bar.dylib, 0x0002): tried: './bar.dylib' (no such file), \
'/System/Volumes/Preboot/Cryptexes/OS./bar.dylib' (no such file), \
'/work/bar.dylib' (no such file), \
'/System/Volumes/Preboot/Cryptexes/OS/work/bar.dylib' (no such file), \
'/usr/lib/./bar.dylib' (no such file, not in dyld cache), \
'./bar.dylib' (no such file)"
        );
    }

    #[test]
    fn dlsym_message_formats() {
        let mut e = ErrorBuf::new();
        format_dlsym_not_found(&mut e, RTLD_DEFAULT, "missing");
        assert_eq!(buf_str(&e), "dlsym(RTLD_DEFAULT, missing): symbol not found");

        format_dlsym_not_found(&mut e, RTLD_NEXT, "missing");
        assert_eq!(buf_str(&e), "dlsym(RTLD_NEXT, missing): symbol not found");

        format_dlsym_not_found(&mut e, RTLD_SELF, "missing");
        assert_eq!(buf_str(&e), "dlsym(RTLD_SELF, missing): symbol not found");

        format_dlsym_not_found(&mut e, RTLD_MAIN_ONLY, "missing");
        assert_eq!(buf_str(&e), "dlsym(RTLD_MAIN_ONLY, missing): symbol not found");

        format_dlsym_not_found(&mut e, 0x1a2b, "foo");
        assert_eq!(buf_str(&e), "dlsym(0x1a2b, foo): symbol not found");

        format_dlsym_invalid_handle(&mut e, 0x1234, "x");
        assert_eq!(buf_str(&e), "dlsym(0x1234, x): invalid handle");

        format_dlsym_invalid_handle(&mut e, 0, "malloc");
        assert_eq!(buf_str(&e), "dlsym(0x0, malloc): invalid handle");
    }

    fn push_struct<T: Copy>(out: &mut Vec<u8>, val: &T) {
        let p = (val as *const T).cast::<u8>();
        // SAFETY: `val` is a `Copy` repr(C) header struct.
        let bytes = unsafe { core::slice::from_raw_parts(p, core::mem::size_of::<T>()) };
        out.extend_from_slice(bytes);
    }

    fn seg_name(s: &[u8]) -> [u8; 16] {
        let mut arr = [0u8; 16];
        arr[..s.len()].copy_from_slice(s);
        arr
    }

    fn build_fake_macho(with_trie: bool) -> Vec<u8> {
        // Layout:
        //   0x000: MachHeader64 (32)
        //   load commands:
        //     LC_SEGMENT_64 __PAGEZERO (72)
        //     LC_SEGMENT_64 __TEXT     (72)  vmaddr=0x0, vmsize=0x1000, fileoff=0
        //     LC_SEGMENT_64 __LINKEDIT (72)  vmaddr=0x1000, vmsize=0x1000, fileoff=0x1000
        //     LC_REEXPORT_DYLIB "/usr/lib/system/libsystem_c.dylib\0"
        //     LC_SYMTAB (24)
        //     [optional] LC_DYLD_EXPORTS_TRIE (16)
        //   0x1000: __LINKEDIT data:
        //     symtab: _exported_fn (0x200), _local_var (0x300)
        //     strtab: "\0_exported_fn\0_local_var\0"
        //     trie:   "_exported_trie" -> 0x250
        let reexp_name = b"/usr/lib/system/libsystem_c.dylib\0";
        let reexp_size = (core::mem::size_of::<DylibCommand>() + reexp_name.len()).next_multiple_of(8);
        let ncmds = if with_trie { 6 } else { 5 };
        let sizeofcmds = core::mem::size_of::<SegmentCommand64>() * 3
            + reexp_size
            + core::mem::size_of::<SymtabCommand>()
            + if with_trie { core::mem::size_of::<LinkeditDataCommand>() } else { 0 };

        let linkedit_off = 0x1000usize;
        let symoff = linkedit_off;
        let nsyms = 2u32;
        let stroff = symoff + nsyms as usize * core::mem::size_of::<Nlist64>();
        let strtab = b"\0_exported_fn\0_local_var\0";
        let trie_off = stroff + strtab.len();

        // Build a minimal trie containing "_exported_trie" -> 0x250.
        // Node 0 (root): term=0, 1 child: "_exported_trie\0", next=node1_off
        // Node 1 (leaf): term=3 [flags=0, uleb(0x250)=0xd0,0x04], 0 children
        let mut trie = Vec::new();
        let edge = b"_exported_trie\0";
        let node1_off = 1 + 1 + edge.len() + 1;
        trie.push(0); // terminal size
        trie.push(1); // child count
        trie.extend_from_slice(edge);
        trie.push(node1_off as u8);
        trie.push(3); // terminal size
        trie.push(0); // flags: regular
        trie.push(0xd0); // 0x250 ULEB128 byte 0
        trie.push(0x04); // 0x250 ULEB128 byte 1
        trie.push(0); // child count

        let mut img = Vec::new();
        let mh = MachHeader64 {
            magic: MH_MAGIC_64,
            cputype: 0x0100_0007,
            cpusubtype: 3,
            filetype: 6,
            ncmds,
            sizeofcmds: sizeofcmds as u32,
            flags: 0,
            reserved: 0,
        };
        push_struct(&mut img, &mh);

        // __PAGEZERO (must be ignored by image_contains).
        push_struct(
            &mut img,
            &SegmentCommand64 {
                cmd: LC_SEGMENT_64,
                cmdsize: core::mem::size_of::<SegmentCommand64>() as u32,
                segname: seg_name(b"__PAGEZERO"),
                vmaddr: 0,
                vmsize: 0x1_0000_0000,
                fileoff: 0,
                filesize: 0,
                maxprot: 0,
                initprot: 0,
                nsects: 0,
                flags: 0,
            },
        );
        // __TEXT.
        push_struct(
            &mut img,
            &SegmentCommand64 {
                cmd: LC_SEGMENT_64,
                cmdsize: core::mem::size_of::<SegmentCommand64>() as u32,
                segname: seg_name(b"__TEXT"),
                vmaddr: 0,
                vmsize: 0x1000,
                fileoff: 0,
                filesize: 0x1000,
                maxprot: 5,
                initprot: 5,
                nsects: 0,
                flags: 0,
            },
        );
        // __LINKEDIT.
        push_struct(
            &mut img,
            &SegmentCommand64 {
                cmd: LC_SEGMENT_64,
                cmdsize: core::mem::size_of::<SegmentCommand64>() as u32,
                segname: seg_name(b"__LINKEDIT"),
                vmaddr: 0x1000,
                vmsize: 0x1000,
                fileoff: 0x1000,
                filesize: 0x1000,
                maxprot: 1,
                initprot: 1,
                nsects: 0,
                flags: 0,
            },
        );
        // LC_REEXPORT_DYLIB.
        push_struct(
            &mut img,
            &DylibCommand {
                cmd: LC_REEXPORT_DYLIB,
                cmdsize: reexp_size as u32,
                name_offset: core::mem::size_of::<DylibCommand>() as u32,
                timestamp: 0,
                current_version: 0,
                compatibility_version: 0,
            },
        );
        img.extend_from_slice(reexp_name);
        while img.len() % 8 != 0 {
            img.push(0);
        }
        // LC_SYMTAB.
        push_struct(
            &mut img,
            &SymtabCommand {
                cmd: LC_SYMTAB,
                cmdsize: core::mem::size_of::<SymtabCommand>() as u32,
                symoff: symoff as u32,
                nsyms,
                stroff: stroff as u32,
                strsize: strtab.len() as u32,
            },
        );
        if with_trie {
            push_struct(
                &mut img,
                &LinkeditDataCommand {
                    cmd: LC_DYLD_EXPORTS_TRIE,
                    cmdsize: core::mem::size_of::<LinkeditDataCommand>() as u32,
                    dataoff: trie_off as u32,
                    datasize: trie.len() as u32,
                },
            );
        }

        img.resize(linkedit_off, 0);
        // Sym 0: external _exported_fn at 0x200
        push_struct(&mut img, &Nlist64 { n_strx: 1, n_type: N_SECT | N_EXT, n_sect: 1, n_desc: 0, n_value: 0x200 });
        // Sym 1: local _local_var at 0x300
        push_struct(&mut img, &Nlist64 { n_strx: 14, n_type: N_SECT, n_sect: 1, n_desc: 0, n_value: 0x300 });
        img.extend_from_slice(strtab);
        img.extend_from_slice(&trie);
        img.resize(0x2000, 0);
        img
    }

    #[test]
    fn macho_lookup_addr_and_reexports() {
        let img = build_fake_macho(true);
        let base = img.as_ptr();
        let slide = base as isize;

        // SAFETY: `img` is a valid in-memory Mach-O 64 image.
        unsafe {
            assert!(image_contains(base, slide, base as usize + 0x200));
            assert!(!image_contains(base, slide, 0x1000));
            assert!(!image_contains(base, slide, 0));

            // Trie hit.
            assert_eq!(lookup_export(base, slide, "exported_trie"), Some(base as usize + 0x250));
            // Leading underscore must NOT match per dlsym.yaml.
            assert_eq!(lookup_export(base, slide, "_exported_trie"), None);
            // Symtab fallback for external symbol.
            assert_eq!(lookup_export(base, slide, "exported_fn"), Some(base as usize + 0x200));
            // Local symbol is not returned by lookup_export.
            assert_eq!(lookup_export(base, slide, "local_var"), None);

            // dladdr finds both external and local symbols at or below addr.
            let hit1 = find_address(base, slide, base as usize + 0x203).unwrap();
            assert_eq!(hit1.addr, base as usize + 0x200);
            let n1 = crate::cstr::strlen(hit1.name);
            assert_eq!(core::slice::from_raw_parts(hit1.name, n1), b"exported_fn");

            let hit2 = find_address(base, slide, base as usize + 0x310).unwrap();
            assert_eq!(hit2.addr, base as usize + 0x300);
            let n2 = crate::cstr::strlen(hit2.name);
            assert_eq!(core::slice::from_raw_parts(hit2.name, n2), b"local_var");

            assert!(find_address(base, slide, base as usize + 0x100).is_none());

            let reexp: Vec<&[u8]> = reexports(base).collect();
            assert_eq!(reexp, alloc::vec![b"/usr/lib/system/libsystem_c.dylib".as_slice()]);
        }
    }

    #[test]
    fn macho_symtab_only_and_null_header() {
        let img = build_fake_macho(false);
        let base = img.as_ptr();
        let slide = base as isize;
        // SAFETY: valid image or null header handled defensively.
        unsafe {
            assert_eq!(lookup_export(base, slide, "exported_fn"), Some(base as usize + 0x200));
            assert_eq!(lookup_export(core::ptr::null(), 0, "x"), None);
            assert!(!image_contains(core::ptr::null(), 0, 0));
            assert!(find_address(core::ptr::null(), 0, 0).is_none());
            assert_eq!(reexports(core::ptr::null()).count(), 0);
        }
    }
}
