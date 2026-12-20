//! Host-testable memory stream logic matching `CreateStreamOnHGlobal` / `IStream` (`objidl.h`).
//!
//! Used for unit-testing `IStream` cursor arithmetic, growth, zero-fill semantics, `SetSize`,
//! `Seek`, and `Clone` independently of `kernel32` `HGLOBAL` handles.

use crate::hresult::{E_OUTOFMEMORY, Hresult, S_FALSE, S_OK, STG_E_INVALIDFUNCTION};
use alloc::rc::Rc;
use alloc::vec::Vec;
use core::cell::RefCell;

/// `STREAM_SEEK_*` origins (`objidl.h`).
pub const STREAM_SEEK_SET: u32 = 0;
pub const STREAM_SEEK_CUR: u32 = 1;
pub const STREAM_SEEK_END: u32 = 2;

/// Pure buffer & cursor helper mirroring `ole32`'s `HGlobalStream`.
#[derive(Debug)]
pub struct MemStream {
    buf: Rc<RefCell<Vec<u8>>>,
    pos: u64,
}

impl Default for MemStream {
    fn default() -> Self {
        Self::new()
    }
}

impl MemStream {
    pub fn new() -> Self {
        Self { buf: Rc::new(RefCell::new(Vec::new())), pos: 0 }
    }

    pub fn from_bytes(bytes: Vec<u8>) -> Self {
        Self { buf: Rc::new(RefCell::new(bytes)), pos: 0 }
    }

    pub fn pos(&self) -> u64 {
        self.pos
    }

    pub fn len(&self) -> u64 {
        self.buf.borrow().len() as u64
    }

    pub fn is_empty(&self) -> bool {
        self.buf.borrow().is_empty()
    }

    pub fn snapshot(&self) -> Vec<u8> {
        self.buf.borrow().clone()
    }

    /// `ISequentialStream::Read`: returns `(hr, bytes_read)`.
    pub fn read(&mut self, out: &mut [u8]) -> (Hresult, usize) {
        let buf = self.buf.borrow();
        let pos = usize::try_from(self.pos).unwrap_or(usize::MAX);
        let avail = buf.len().saturating_sub(pos);
        let n = out.len().min(avail);
        if n > 0 {
            out[..n].copy_from_slice(&buf[pos..pos + n]);
        }
        drop(buf);
        self.pos = self.pos.saturating_add(n as u64);
        let hr = if n == out.len() { S_OK } else { S_FALSE };
        (hr, n)
    }

    /// `ISequentialStream::Write`: extends and zero-fills gaps past EOF.
    pub fn write(&mut self, data: &[u8]) -> Result<usize, Hresult> {
        let pos = usize::try_from(self.pos).map_err(|_| E_OUTOFMEMORY)?;
        let end = pos.checked_add(data.len()).ok_or(E_OUTOFMEMORY)?;
        let mut buf = self.buf.borrow_mut();
        if end > buf.len() {
            buf.resize(end, 0);
        }
        buf[pos..end].copy_from_slice(data);
        drop(buf);
        self.pos = end as u64;
        Ok(data.len())
    }

    /// `IStream::Seek`.
    pub fn seek(&mut self, offset: i64, origin: u32) -> Result<u64, Hresult> {
        let target = seek_target(self.pos, self.buf.borrow().len() as u64, offset, origin)?;
        self.pos = target;
        Ok(target)
    }

    /// `IStream::SetSize`: growing zero-fills; shrinking truncates.
    pub fn set_size(&mut self, new_size: u64) -> Hresult {
        let Ok(n) = usize::try_from(new_size) else { return E_OUTOFMEMORY };
        self.buf.borrow_mut().resize(n, 0);
        S_OK
    }

    /// `IStream::Clone`: shares the underlying buffer with an independent seek cursor.
    pub fn clone_stream(&self) -> Self {
        Self { buf: Rc::clone(&self.buf), pos: self.pos }
    }
}

/// Compute the seek target for `IStream::Seek`, shared by `ole32/src/stream.rs`.
pub fn seek_target(pos: u64, len: u64, dlib_move: i64, origin: u32) -> Result<u64, Hresult> {
    let base: i64 = match origin {
        STREAM_SEEK_SET => 0,
        STREAM_SEEK_CUR => pos as i64,
        STREAM_SEEK_END => len as i64,
        _ => return Err(STG_E_INVALIDFUNCTION),
    };
    let target = base.checked_add(dlib_move).ok_or(STG_E_INVALIDFUNCTION)?;
    if target < 0 {
        return Err(STG_E_INVALIDFUNCTION);
    }
    Ok(target as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn write_seek_read_roundtrip() {
        let mut s = MemStream::new();
        assert_eq!(s.write(b"hello"), Ok(5));
        assert_eq!(s.seek(0, STREAM_SEEK_SET), Ok(0));
        let mut buf = [0u8; 5];
        assert_eq!(s.read(&mut buf), (S_OK, 5));
        assert_eq!(&buf, b"hello");

        // Partial read past EOF returns S_FALSE.
        assert_eq!(s.seek(-2, STREAM_SEEK_END), Ok(3));
        let mut big = [0u8; 8];
        assert_eq!(s.read(&mut big), (S_FALSE, 2));
        assert_eq!(&big[..2], b"lo");
    }

    #[test]
    fn write_past_eof_zero_fills_and_set_size_truncates() {
        let mut s = MemStream::from_bytes(alloc::vec![1, 2]);
        assert_eq!(s.seek(5, STREAM_SEEK_SET), Ok(5));
        assert_eq!(s.write(&[9]), Ok(1));
        assert_eq!(s.snapshot(), alloc::vec![1, 2, 0, 0, 0, 9]);

        assert_eq!(s.set_size(8), S_OK);
        assert_eq!(s.snapshot(), alloc::vec![1, 2, 0, 0, 0, 9, 0, 0]);
        assert_eq!(s.set_size(2), S_OK);
        assert_eq!(s.snapshot(), alloc::vec![1, 2]);
    }

    #[test]
    fn clone_shares_buffer_with_independent_cursor() {
        let mut a = MemStream::from_bytes(alloc::vec![10, 20, 30, 40]);
        assert_eq!(a.seek(1, STREAM_SEEK_SET), Ok(1));
        let mut b = a.clone_stream();
        assert_eq!(b.write(&[99]), Ok(1));
        assert_eq!(a.pos(), 1);
        assert_eq!(b.pos(), 2);
        let mut out = [0u8; 1];
        assert_eq!(a.read(&mut out), (S_OK, 1));
        assert_eq!(out, [99]);
    }

    #[test]
    fn invalid_seek_rejected() {
        let mut s = MemStream::from_bytes(alloc::vec![1, 2, 3]);
        assert_eq!(s.seek(-1, STREAM_SEEK_SET), Err(STG_E_INVALIDFUNCTION));
        assert_eq!(s.seek(0, 99), Err(STG_E_INVALIDFUNCTION));
        assert_eq!(seek_target(2, 5, -3, STREAM_SEEK_CUR), Err(STG_E_INVALIDFUNCTION));
        assert_eq!(seek_target(2, 5, -2, STREAM_SEEK_END), Ok(3));
    }
}
