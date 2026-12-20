//! Host-testable OLE helper logic (`objidl.h`): `STGMEDIUM` release dispatch (`ReleaseStgMedium`)
//! and `ILockBytes` byte-buffer semantics (`CreateILockBytesOnHGlobal`).
//!
//! Sources (clean room, CLEAN_ROOM.md): Microsoft Learn pages for `ReleaseStgMedium`,
//! `STGMEDIUM`, `TYMED`, `CreateILockBytesOnHGlobal`, `GetHGlobalFromILockBytes`, and
//! `ILockBytes`; constants from `objidl.h`.

use crate::hresult::{E_OUTOFMEMORY, Hresult, S_OK};
use alloc::vec::Vec;

/// `TYMED` flags (`objidl.h`).
pub const TYMED_NULL: u32 = 0;
pub const TYMED_HGLOBAL: u32 = 1;
pub const TYMED_FILE: u32 = 2;
pub const TYMED_ISTREAM: u32 = 4;
pub const TYMED_ISTORAGE: u32 = 8;
pub const TYMED_GDI: u32 = 16;
pub const TYMED_MFPICT: u32 = 32;
pub const TYMED_ENHMF: u32 = 64;

/// What `ReleaseStgMedium` must free for a `STGMEDIUM` before clearing `tymed` to `TYMED_NULL`.
///
/// Per Microsoft Learn ("ReleaseStgMedium"): if `pUnkForRelease` is non-NULL, the caller releases
/// that object instead of freeing the medium handle directly; otherwise the medium's own handle
/// is freed according to `tymed`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StgMediumRelease {
    /// Nothing to free (NULL medium or `TYMED_NULL`).
    Nothing,
    /// Call `IUnknown::Release` on `pUnkForRelease` (and do not free the payload).
    ReleaseUnk,
    /// Call `GlobalFree` on `hGlobal` (also used for `TYMED_MFPICT` outer handle if needed).
    GlobalFree,
    /// Call `CoTaskMemFree` on `lpszFileName`.
    CoTaskMemFree,
    /// Call `IUnknown::Release` on `pstm` / `pstg`.
    ReleaseInterface,
    /// GDI object (`TYMED_GDI`) — caller frees via `DeleteObject` if available.
    DeleteGdiObject,
    /// Enhanced metafile (`TYMED_ENHMF`) — caller frees via `DeleteEnhMetaFile` if available.
    DeleteEnhMetaFile,
}

/// Decide what `ReleaseStgMedium` should do for `(tymed, has_punk_for_release)`.
pub const fn stg_medium_release_action(tymed: u32, has_punk_for_release: bool) -> StgMediumRelease {
    if has_punk_for_release {
        return StgMediumRelease::ReleaseUnk;
    }
    match tymed {
        TYMED_HGLOBAL | TYMED_MFPICT => StgMediumRelease::GlobalFree,
        TYMED_FILE => StgMediumRelease::CoTaskMemFree,
        TYMED_ISTREAM | TYMED_ISTORAGE => StgMediumRelease::ReleaseInterface,
        TYMED_GDI => StgMediumRelease::DeleteGdiObject,
        TYMED_ENHMF => StgMediumRelease::DeleteEnhMetaFile,
        _ => StgMediumRelease::Nothing,
    }
}

/// Host-testable byte-array model mirroring `ole32`'s `HGlobalLockBytes` (`ILockBytes`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LockBytes {
    buf: Vec<u8>,
}

impl LockBytes {
    pub fn new() -> Self {
        Self { buf: Vec::new() }
    }

    pub fn from_bytes(bytes: Vec<u8>) -> Self {
        Self { buf: bytes }
    }

    pub fn size(&self) -> u64 {
        self.buf.len() as u64
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.buf
    }

    /// `ILockBytes::ReadAt`: copies up to `out.len()` bytes starting at `offset`, returning bytes read.
    pub fn read_at(&self, offset: u64, out: &mut [u8]) -> usize {
        let Some(pos) = usize::try_from(offset).ok() else {
            return 0;
        };
        let avail = self.buf.len().saturating_sub(pos);
        let n = out.len().min(avail);
        if n > 0 {
            out[..n].copy_from_slice(&self.buf[pos..pos + n]);
        }
        n
    }

    /// `ILockBytes::WriteAt`: writes `data` at `offset`, growing and zero-filling gaps if needed.
    pub fn write_at(&mut self, offset: u64, data: &[u8]) -> Result<usize, Hresult> {
        let pos = usize::try_from(offset).map_err(|_| E_OUTOFMEMORY)?;
        let end = pos.checked_add(data.len()).ok_or(E_OUTOFMEMORY)?;
        if end > self.buf.len() {
            self.buf.resize(end, 0);
        }
        if !data.is_empty() {
            self.buf[pos..end].copy_from_slice(data);
        }
        Ok(data.len())
    }

    /// `ILockBytes::SetSize`: growing zero-fills; shrinking truncates.
    pub fn set_size(&mut self, new_size: u64) -> Hresult {
        let Ok(n) = usize::try_from(new_size) else {
            return E_OUTOFMEMORY;
        };
        self.buf.resize(n, 0);
        S_OK
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stg_medium_release_respects_punk_for_release() {
        assert_eq!(stg_medium_release_action(TYMED_HGLOBAL, false), StgMediumRelease::GlobalFree);
        assert_eq!(stg_medium_release_action(TYMED_FILE, false), StgMediumRelease::CoTaskMemFree);
        assert_eq!(stg_medium_release_action(TYMED_ISTREAM, false), StgMediumRelease::ReleaseInterface);
        assert_eq!(stg_medium_release_action(TYMED_ISTORAGE, false), StgMediumRelease::ReleaseInterface);
        assert_eq!(stg_medium_release_action(TYMED_GDI, false), StgMediumRelease::DeleteGdiObject);
        assert_eq!(stg_medium_release_action(TYMED_ENHMF, false), StgMediumRelease::DeleteEnhMetaFile);
        assert_eq!(stg_medium_release_action(TYMED_NULL, false), StgMediumRelease::Nothing);
        assert_eq!(stg_medium_release_action(TYMED_HGLOBAL, true), StgMediumRelease::ReleaseUnk);
        assert_eq!(stg_medium_release_action(TYMED_ISTREAM, true), StgMediumRelease::ReleaseUnk);
        assert_eq!(stg_medium_release_action(TYMED_NULL, true), StgMediumRelease::ReleaseUnk);
    }

    #[test]
    fn lock_bytes_read_write_gap_and_resize() {
        let mut lb = LockBytes::new();
        assert_eq!(lb.write_at(3, b"abc"), Ok(3));
        assert_eq!(lb.size(), 6);
        assert_eq!(lb.as_bytes(), &[0, 0, 0, b'a', b'b', b'c']);

        let mut buf = [0xFFu8; 4];
        assert_eq!(lb.read_at(4, &mut buf), 2);
        assert_eq!(&buf[..2], b"bc");

        assert_eq!(lb.set_size(4), S_OK);
        assert_eq!(lb.as_bytes(), &[0, 0, 0, b'a']);
        assert_eq!(lb.set_size(6), S_OK);
        assert_eq!(lb.as_bytes(), &[0, 0, 0, b'a', 0, 0]);
        assert_eq!(lb.read_at(u64::MAX, &mut buf), 0);
    }
}
