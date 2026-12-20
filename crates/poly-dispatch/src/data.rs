//! Immutable byte-buffer objects (`dispatch_data_*`).
//!
//! Provides a `no_std` + `alloc` representation backing `dispatch_data_create`,
//! `dispatch_data_get_size`, `dispatch_data_create_map`, and
//! `dispatch_data_create_concat`.

use alloc::vec::Vec;

/// An immutable dispatch data buffer composed of zero or more contiguous bytes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DispatchData {
    bytes: Vec<u8>,
}

impl DispatchData {
    /// Creates an empty `DispatchData` (`dispatch_data_empty` equivalent).
    pub const fn empty() -> Self {
        Self { bytes: Vec::new() }
    }

    /// Creates a `DispatchData` holding a copy of `bytes`.
    pub fn from_bytes(bytes: &[u8]) -> Self {
        if bytes.is_empty() {
            return Self::empty();
        }
        let mut out = Vec::with_capacity(bytes.len());
        out.extend_from_slice(bytes);
        Self { bytes: out }
    }

    /// Creates a `DispatchData` taking ownership of an existing `Vec<u8>`.
    pub fn from_vec(bytes: Vec<u8>) -> Self {
        Self { bytes }
    }

    /// Returns the total byte length (`dispatch_data_get_size`).
    #[inline]
    pub fn size(&self) -> usize {
        self.bytes.len()
    }

    /// Returns `true` if this data object contains zero bytes.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }

    /// Returns the contiguous backing slice (`dispatch_data_create_map`).
    #[inline]
    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// Returns a contiguous mapped copy of this data object.
    pub fn map(&self) -> Self {
        Self::from_bytes(&self.bytes)
    }

    /// Concatenates `self` followed by `other` (`dispatch_data_create_concat`).
    pub fn concat(&self, other: &Self) -> Self {
        if self.is_empty() {
            return other.clone();
        }
        if other.is_empty() {
            return self.clone();
        }
        let mut out = Vec::with_capacity(self.bytes.len().saturating_add(other.bytes.len()));
        out.extend_from_slice(&self.bytes);
        out.extend_from_slice(&other.bytes);
        Self { bytes: out }
    }

    /// Extracts a subrange clamped to the bounds of `self`.
    pub fn subrange(&self, offset: usize, length: usize) -> Self {
        if offset >= self.bytes.len() || length == 0 {
            return Self::empty();
        }
        let end = offset.saturating_add(length).min(self.bytes.len());
        Self::from_bytes(&self.bytes[offset..end])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_and_from_bytes() {
        let empty = DispatchData::empty();
        assert!(empty.is_empty());
        assert_eq!(empty.size(), 0);
        assert_eq!(empty.as_bytes(), b"");

        let from_empty = DispatchData::from_bytes(b"");
        assert_eq!(from_empty, empty);

        let data = DispatchData::from_bytes(b"hello world");
        assert!(!data.is_empty());
        assert_eq!(data.size(), 11);
        assert_eq!(data.as_bytes(), b"hello world");

        let mapped = data.map();
        assert_eq!(mapped, data);
        assert_eq!(mapped.as_bytes(), b"hello world");
    }

    #[test]
    fn concat_handles_empty_and_multiple_regions() {
        let empty = DispatchData::empty();
        let a = DispatchData::from_bytes(b"foo");
        let b = DispatchData::from_bytes(b"bar");
        let c = DispatchData::from_bytes(b"baz");

        assert_eq!(empty.concat(&empty), empty);
        assert_eq!(empty.concat(&a), a);
        assert_eq!(a.concat(&empty), a);

        let ab = a.concat(&b);
        assert_eq!(ab.size(), 6);
        assert_eq!(ab.as_bytes(), b"foobar");

        let abc = ab.concat(&c);
        assert_eq!(abc.size(), 9);
        assert_eq!(abc.as_bytes(), b"foobarbaz");
    }

    #[test]
    fn subrange_clamps_safely() {
        let data = DispatchData::from_bytes(b"abcdef");
        assert_eq!(data.subrange(0, 3).as_bytes(), b"abc");
        assert_eq!(data.subrange(2, 100).as_bytes(), b"cdef");
        assert_eq!(data.subrange(6, 5).as_bytes(), b"");
        assert_eq!(data.subrange(10, 5).as_bytes(), b"");
        assert_eq!(data.subrange(2, 0).as_bytes(), b"");
        assert_eq!(data.subrange(1, usize::MAX).as_bytes(), b"bcdef");
    }
}
