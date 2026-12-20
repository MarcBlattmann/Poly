//! Clean-room symbol handler state, module registry, PE export table parser,
//! and bounds-checked x64 frame walker for `dbghelp.dll`.

use alloc::string::String;
use alloc::vec::Vec;

/// An exported or registered symbol inside a loaded module.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SymbolEntry {
    pub rva: u32,
    pub name: String,
}

/// A module registered in a symbol handler session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoadedModule {
    pub base: u64,
    pub size: u32,
    pub checksum: u32,
    pub timestamp: u32,
    pub image_name: Vec<u16>,
    pub module_name: Vec<u16>,
    /// Sorted by `rva` ascending.
    pub symbols: Vec<SymbolEntry>,
}

/// Per-process symbol handler session (`SymInitialize` .. `SymCleanup`).
#[derive(Clone, Debug, Default)]
pub struct SymSession {
    pub process: usize,
    pub search_path: Vec<u16>,
    pub modules: Vec<LoadedModule>,
}

/// Process-wide table of initialized symbol handler sessions.
#[derive(Clone, Debug, Default)]
pub struct SymTable {
    sessions: Vec<SymSession>,
}

/// Errors returned by [`SymTable`] operations (Win32 `winerror.h` codes).
pub mod error {
    pub const ERROR_INVALID_HANDLE: u32 = 6;
    pub const ERROR_INVALID_PARAMETER: u32 = 87;
    pub const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
    pub const ERROR_MOD_NOT_FOUND: u32 = 126;
    pub const ERROR_INVALID_ADDRESS: u32 = 487;
}

impl SymTable {
    pub const fn new() -> Self {
        Self { sessions: Vec::new() }
    }

    /// Initialize a session for `process`. Returns `Err(ERROR_INVALID_PARAMETER)`
    /// if `process` is already initialized (matching Learn for `SymInitialize`).
    pub fn initialize(&mut self, process: usize, search_path: Option<&[u16]>) -> Result<(), u32> {
        if self.sessions.iter().any(|s| s.process == process) {
            return Err(error::ERROR_INVALID_PARAMETER);
        }
        self.sessions.push(SymSession {
            process,
            search_path: search_path.map(|s| s.to_vec()).unwrap_or_default(),
            modules: Vec::new(),
        });
        Ok(())
    }

    /// Clean up a session for `process`.
    pub fn cleanup(&mut self, process: usize) -> Result<(), u32> {
        let Some(pos) = self.sessions.iter().position(|s| s.process == process) else {
            return Err(error::ERROR_INVALID_HANDLE);
        };
        self.sessions.swap_remove(pos);
        Ok(())
    }

    /// Whether `process` has been initialized.
    pub fn is_initialized(&self, process: usize) -> bool {
        self.sessions.iter().any(|s| s.process == process)
    }

    pub fn set_search_path(&mut self, process: usize, path: &[u16]) -> Result<(), u32> {
        let s = self.sessions.iter_mut().find(|s| s.process == process).ok_or(error::ERROR_INVALID_HANDLE)?;
        s.search_path.clear();
        s.search_path.extend_from_slice(path);
        Ok(())
    }

    pub fn get_search_path(&self, process: usize) -> Result<&[u16], u32> {
        let s = self.sessions.iter().find(|s| s.process == process).ok_or(error::ERROR_INVALID_HANDLE)?;
        Ok(&s.search_path)
    }

    /// Register a module in `process`'s session.
    ///
    /// Returns `Ok(Some(base))` when newly loaded, `Ok(None)` if a module at
    /// `base` is already registered (Learn: `SymLoadModuleExW` returns 0 with
    /// `ERROR_SUCCESS` when already loaded).
    pub fn load_module(&mut self, process: usize, mut module: LoadedModule) -> Result<Option<u64>, u32> {
        let s = self.sessions.iter_mut().find(|s| s.process == process).ok_or(error::ERROR_INVALID_HANDLE)?;
        if s.modules.iter().any(|m| m.base == module.base) {
            return Ok(None);
        }
        module.symbols.sort_by_key(|e| e.rva);
        let base = module.base;
        s.modules.push(module);
        Ok(Some(base))
    }

    pub fn unload_module(&mut self, process: usize, base: u64) -> Result<(), u32> {
        let s = self.sessions.iter_mut().find(|s| s.process == process).ok_or(error::ERROR_INVALID_HANDLE)?;
        let Some(pos) = s.modules.iter().position(|m| m.base == base) else {
            return Err(error::ERROR_MOD_NOT_FOUND);
        };
        s.modules.swap_remove(pos);
        Ok(())
    }

    pub fn modules(&self, process: usize) -> Result<&[LoadedModule], u32> {
        let s = self.sessions.iter().find(|s| s.process == process).ok_or(error::ERROR_INVALID_HANDLE)?;
        Ok(&s.modules)
    }

    pub fn find_module(&self, process: usize, addr: u64) -> Option<&LoadedModule> {
        let s = self.sessions.iter().find(|s| s.process == process)?;
        s.modules.iter().find(|m| {
            let end = m.base.saturating_add(u64::from(m.size));
            if m.size == 0 { addr == m.base } else { addr >= m.base && addr < end }
        })
    }

    /// Resolve `addr` to the nearest symbol at or before `addr` in its module.
    /// Returns `(module, symbol, displacement)`.
    pub fn sym_from_addr(&self, process: usize, addr: u64) -> Result<(&LoadedModule, &SymbolEntry, u64), u32> {
        let m = self.find_module(process, addr).ok_or(error::ERROR_MOD_NOT_FOUND)?;
        let rva_u64 = addr.saturating_sub(m.base);
        let rva = u32::try_from(rva_u64).map_err(|_| error::ERROR_MOD_NOT_FOUND)?;
        if m.symbols.is_empty() {
            return Err(error::ERROR_MOD_NOT_FOUND);
        }
        let idx = match m.symbols.binary_search_by_key(&rva, |e| e.rva) {
            Ok(i) => i,
            Err(0) => return Err(error::ERROR_MOD_NOT_FOUND),
            Err(i) => i - 1,
        };
        let sym = &m.symbols[idx];
        let disp = u64::from(rva - sym.rva);
        Ok((m, sym, disp))
    }
}

/// Extract named exports from a mapped PE32 or PE32+ image (`read` reads
/// `buf.len()` bytes starting at the given RVA). Safe and bounds-checked.
pub fn read_pe_exports(image_size: u32, mut read: impl FnMut(u32, &mut [u8]) -> bool) -> Vec<SymbolEntry> {
    let mut dos = [0u8; 64];
    if !read(0, &mut dos) || u16::from_le_bytes([dos[0], dos[1]]) != 0x5A4D {
        return Vec::new();
    }
    let lfanew = u32::from_le_bytes([dos[0x3C], dos[0x3D], dos[0x3E], dos[0x3F]]);
    if lfanew < 0x40 || lfanew.saturating_add(24 + 120) > image_size && image_size != 0 {
        return Vec::new();
    }
    let mut nt_hdr = [0u8; 24 + 128];
    if !read(lfanew, &mut nt_hdr) || u32::from_le_bytes([nt_hdr[0], nt_hdr[1], nt_hdr[2], nt_hdr[3]]) != 0x0000_4550 {
        return Vec::new();
    }
    let magic = u16::from_le_bytes([nt_hdr[24], nt_hdr[25]]);
    let dd_offset = match magic {
        0x10B => 24 + 96,  // PE32
        0x20B => 24 + 112, // PE32+
        _ => return Vec::new(),
    };
    let exp_rva = u32::from_le_bytes(nt_hdr[dd_offset..dd_offset + 4].try_into().unwrap_or([0; 4]));
    let exp_size = u32::from_le_bytes(nt_hdr[dd_offset + 4..dd_offset + 8].try_into().unwrap_or([0; 4]));
    if exp_rva == 0 || exp_size < 40 {
        return Vec::new();
    }
    let mut exp = [0u8; 40];
    if !read(exp_rva, &mut exp) {
        return Vec::new();
    }
    let rd_u32 = |b: &[u8], o: usize| u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]]);
    let num_funcs = rd_u32(&exp, 20);
    let num_names = rd_u32(&exp, 24).min(4096);
    let funcs_rva = rd_u32(&exp, 28);
    let names_rva = rd_u32(&exp, 32);
    let ords_rva = rd_u32(&exp, 36);
    if funcs_rva == 0 || names_rva == 0 || ords_rva == 0 {
        return Vec::new();
    }

    let mut out = Vec::with_capacity(num_names as usize);
    let mut buf4 = [0u8; 4];
    let mut buf2 = [0u8; 2];
    let mut name_buf = [0u8; 128];
    for i in 0..num_names {
        if !read(ords_rva.saturating_add(i * 2), &mut buf2) {
            break;
        }
        let ord = u32::from(u16::from_le_bytes(buf2));
        if ord >= num_funcs {
            continue;
        }
        if !read(funcs_rva.saturating_add(ord * 4), &mut buf4) {
            continue;
        }
        let fn_rva = u32::from_le_bytes(buf4);
        // Skip forwarders (pointing inside the export directory itself).
        if fn_rva == 0 || (fn_rva >= exp_rva && fn_rva < exp_rva.saturating_add(exp_size)) {
            continue;
        }
        if !read(names_rva.saturating_add(i * 4), &mut buf4) {
            continue;
        }
        let name_rva = u32::from_le_bytes(buf4);
        if !read(name_rva, &mut name_buf) {
            continue;
        }
        let len = name_buf.iter().position(|&b| b == 0).unwrap_or(name_buf.len());
        if let Ok(name) = core::str::from_utf8(&name_buf[..len])
            && !name.is_empty()
        {
            out.push(SymbolEntry { rva: fn_rva, name: String::from(name) });
        }
    }
    out.sort_by_key(|e| e.rva);
    out
}

/// Step one x64 frame-pointer record (`[caller_fp, ret_addr]` at `fp`).
///
/// Validates alignment, non-zero `fp`, and forward progress (`caller_fp > fp`
/// or `caller_fp == 0` at the bottom). Returns `Some((caller_fp, ret_addr))`
/// when a valid caller frame is read, or `None` when the walk ends.
pub fn step_frame_x64(fp: u64, mut read_qword: impl FnMut(u64) -> Option<u64>) -> Option<(u64, u64)> {
    if fp == 0 || !fp.is_multiple_of(8) {
        return None;
    }
    let ret_addr = read_qword(fp.checked_add(8)?)?;
    if ret_addr == 0 {
        return None;
    }
    let caller_fp = read_qword(fp)?;
    if caller_fp != 0 && caller_fp <= fp {
        // Return the frame's return address with bottom marker to avoid looping.
        return Some((0, ret_addr));
    }
    Some((caller_fp, ret_addr))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utf16(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    #[test]
    fn sym_table_lifecycle_search_path_and_modules() {
        let mut t = SymTable::new();
        assert_eq!(t.cleanup(1), Err(error::ERROR_INVALID_HANDLE));
        assert_eq!(t.get_search_path(1), Err(error::ERROR_INVALID_HANDLE));

        assert_eq!(t.initialize(1, Some(&utf16("C:\\syms"))), Ok(()));
        assert_eq!(t.initialize(1, None), Err(error::ERROR_INVALID_PARAMETER));
        assert_eq!(t.get_search_path(1), Ok(utf16("C:\\syms").as_slice()));
        assert_eq!(t.set_search_path(1, &utf16("D:\\symbols")), Ok(()));
        assert_eq!(t.get_search_path(1), Ok(utf16("D:\\symbols").as_slice()));

        let m = LoadedModule {
            base: 0x1000_0000,
            size: 0x10000,
            checksum: 0,
            timestamp: 0,
            image_name: utf16("C:\\app\\foo.dll"),
            module_name: utf16("foo"),
            symbols: alloc::vec![
                SymbolEntry { rva: 0x2000, name: String::from("bar") },
                SymbolEntry { rva: 0x1000, name: String::from("foo") },
            ],
        };
        assert_eq!(t.load_module(1, m.clone()), Ok(Some(0x1000_0000)));
        assert_eq!(t.load_module(1, m), Ok(None));

        let (found_mod, sym, disp) = t.sym_from_addr(1, 0x1000_1020).unwrap();
        assert_eq!(found_mod.base, 0x1000_0000);
        assert_eq!(sym.name, "foo");
        assert_eq!(disp, 0x20);

        let (_, sym2, disp2) = t.sym_from_addr(1, 0x1000_2000).unwrap();
        assert_eq!(sym2.name, "bar");
        assert_eq!(disp2, 0);

        assert_eq!(t.sym_from_addr(1, 0x1000_0500), Err(error::ERROR_MOD_NOT_FOUND));
        assert_eq!(t.unload_module(1, 0x1000_0000), Ok(()));
        assert_eq!(t.unload_module(1, 0x1000_0000), Err(error::ERROR_MOD_NOT_FOUND));
        assert_eq!(t.cleanup(1), Ok(()));
        assert!(!t.is_initialized(1));
    }

    #[test]
    fn parses_pe_export_table() {
        let mut img = alloc::vec![0u8; 0x1000];
        img[0..2].copy_from_slice(b"MZ");
        img[0x3C..0x40].copy_from_slice(&0x80u32.to_le_bytes());
        img[0x80..0x84].copy_from_slice(b"PE\0\0");
        img[0x98..0x9A].copy_from_slice(&0x20Bu16.to_le_bytes()); // PE32+
        // Export directory at RVA 0x400, size 0x100.
        let dd = 0x98 + 112;
        img[dd..dd + 4].copy_from_slice(&0x400u32.to_le_bytes());
        img[dd + 4..dd + 8].copy_from_slice(&0x100u32.to_le_bytes());
        img[0x400 + 20..0x400 + 24].copy_from_slice(&2u32.to_le_bytes()); // NumberOfFunctions
        img[0x400 + 24..0x400 + 28].copy_from_slice(&2u32.to_le_bytes()); // NumberOfNames
        img[0x400 + 28..0x400 + 32].copy_from_slice(&0x500u32.to_le_bytes()); // AddressOfFunctions
        img[0x400 + 32..0x400 + 36].copy_from_slice(&0x520u32.to_le_bytes()); // AddressOfNames
        img[0x400 + 36..0x400 + 40].copy_from_slice(&0x540u32.to_le_bytes()); // AddressOfNameOrdinals
        // Functions: [0x2000, 0x1200]
        img[0x500..0x504].copy_from_slice(&0x2000u32.to_le_bytes());
        img[0x504..0x508].copy_from_slice(&0x1200u32.to_le_bytes());
        // Name RVAs
        img[0x520..0x524].copy_from_slice(&0x600u32.to_le_bytes());
        img[0x524..0x528].copy_from_slice(&0x620u32.to_le_bytes());
        // Ordinals
        img[0x540..0x542].copy_from_slice(&0u16.to_le_bytes());
        img[0x542..0x544].copy_from_slice(&1u16.to_le_bytes());
        // Strings
        img[0x600..0x605].copy_from_slice(b"beta\0");
        img[0x620..0x626].copy_from_slice(b"alpha\0");

        let syms = read_pe_exports(img.len() as u32, |rva, buf| {
            let start = rva as usize;
            let end = start + buf.len();
            if end > img.len() {
                return false;
            }
            buf.copy_from_slice(&img[start..end]);
            true
        });
        assert_eq!(syms.len(), 2);
        assert_eq!((syms[0].rva, syms[0].name.as_str()), (0x1200, "alpha"));
        assert_eq!((syms[1].rva, syms[1].name.as_str()), (0x2000, "beta"));
    }

    #[test]
    fn step_frame_x64_checks_alignment_and_progress() {
        let mut stack = alloc::vec![0u64; 16];
        let base = 0x1000u64;
        // frame at slot 2 -> caller at slot 8, ret 0x401000
        stack[2] = base + 8 * 8;
        stack[3] = 0x401000;
        // frame at slot 8 -> bottom (0), ret 0x402000
        stack[8] = 0;
        stack[9] = 0x402000;

        let read = |addr: u64| {
            let off = addr.checked_sub(base)?;
            let idx = (off / 8) as usize;
            stack.get(idx).copied()
        };
        assert_eq!(step_frame_x64(base + 16, read), Some((base + 64, 0x401000)));
        assert_eq!(step_frame_x64(base + 64, read), Some((0, 0x402000)));
        assert_eq!(step_frame_x64(0, read), None);
        assert_eq!(step_frame_x64(base + 3, read), None);

        // Self-loop terminates with caller_fp = 0.
        stack[10] = base + 10 * 8;
        stack[11] = 0x403000;
        let read2 = |addr: u64| {
            let off = addr.checked_sub(base)?;
            let idx = (off / 8) as usize;
            stack.get(idx).copied()
        };
        assert_eq!(step_frame_x64(base + 10 * 8, read2), Some((0, 0x403000)));
    }
}
