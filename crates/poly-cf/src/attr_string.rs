//! Run-length-encoded attribute storage for `CFAttributedString` and
//! `CFMutableAttributedString` (`<CoreFoundation/CFAttributedString.h>`).
//!
//! Runs are contiguous, non-empty, and coalesced whenever adjacent runs hold
//! equal attribute maps. String indices and lengths are measured in UTF-16
//! code units, matching `CFString`.
//!
//! Storing a smart-pointer value type `V` whose `Clone` retains and `Drop`
//! releases guarantees exact reference-count balance across splits, merges,
//! slices, and replacements.

use alloc::vec::Vec;
use core::ops::Range;

/// One `(utf16_key, value)` attribute entry.
pub type AttrEntry<V> = (Vec<u16>, V);

/// One contiguous span sharing the same attribute key/value pairs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Run<V> {
    pub len: usize,
    /// Unique `(utf16_key, value)` pairs.
    pub attrs: Vec<AttrEntry<V>>,
}

/// Attribute runs covering `0..total_len`.
#[derive(Clone, Debug)]
pub struct AttrRuns<V> {
    runs: Vec<Run<V>>,
}

impl<V: Clone> AttrRuns<V> {
    /// Create empty attributes covering `len` UTF-16 units.
    pub fn new(len: usize) -> Self {
        let mut runs = Vec::new();
        if len > 0 {
            runs.push(Run { len, attrs: Vec::new() });
        }
        Self { runs }
    }

    /// Total length covered by all runs.
    pub fn total_len(&self) -> usize {
        self.runs.iter().map(|r| r.len).sum()
    }

    /// Underlying runs slice.
    pub fn runs(&self) -> &[Run<V>] {
        &self.runs
    }

    /// Synchronize the covered length to `new_len` (used when callers edit
    /// `CFAttributedStringGetMutableString` directly).
    pub fn sync_len(&mut self, new_len: usize, eq: impl Fn(&V, &V) -> bool) {
        let cur = self.total_len();
        if new_len == cur {
            return;
        }
        if new_len > cur {
            let grow = new_len - cur;
            let inherit = self.runs.last().map(|r| r.attrs.clone()).unwrap_or_default();
            self.runs.push(Run { len: grow, attrs: inherit });
            self.coalesce(&eq);
        } else {
            self.replace_range(new_len, cur - new_len, 0, &[], eq);
        }
    }

    /// Return the attributes and full effective range of the run containing
    /// `loc`. Returns `None` if `loc >= total_len()`.
    pub fn attributes_at(&self, loc: usize) -> Option<(&[AttrEntry<V>], Range<usize>)> {
        let mut pos = 0;
        for run in &self.runs {
            let end = pos + run.len;
            if loc < end {
                return Some((&run.attrs, pos..end));
            }
            pos = end;
        }
        None
    }

    /// Return the value of `key` at `loc` and its longest contiguous effective
    /// range within `limit` (using `eq` to merge adjacent runs that share the
    /// same value for `key`).
    pub fn attribute_at(
        &self,
        loc: usize,
        key: &[u16],
        limit: Range<usize>,
        eq: impl Fn(&V, &V) -> bool,
    ) -> Option<(Option<&V>, Range<usize>)> {
        let total = self.total_len();
        if loc >= total {
            return None;
        }
        let lim_start = limit.start.min(total);
        let lim_end = limit.end.min(total);

        let mut pos = 0;
        let mut idx = 0;
        for (i, run) in self.runs.iter().enumerate() {
            let end = pos + run.len;
            if loc < end {
                idx = i;
                break;
            }
            pos = end;
        }
        let val = lookup_key(&self.runs[idx].attrs, key);

        let mut eff_start = pos;
        let mut eff_end = pos + self.runs[idx].len;

        // Extend backward while the same attribute value holds.
        let mut i = idx;
        while i > 0 && eff_start > lim_start {
            i -= 1;
            let prev = lookup_key(&self.runs[i].attrs, key);
            if opt_eq(prev, val, &eq) {
                eff_start -= self.runs[i].len;
            } else {
                break;
            }
        }
        // Extend forward while the same attribute value holds.
        let mut j = idx + 1;
        while j < self.runs.len() && eff_end < lim_end {
            let next = lookup_key(&self.runs[j].attrs, key);
            if opt_eq(next, val, &eq) {
                eff_end += self.runs[j].len;
                j += 1;
            } else {
                break;
            }
        }
        Some((val, eff_start.max(lim_start)..eff_end.min(lim_end)))
    }

    /// Return attributes at `loc` and longest effective range clipped to `limit`.
    pub fn attributes_at_limited(&self, loc: usize, limit: Range<usize>) -> Option<(&[AttrEntry<V>], Range<usize>)> {
        let (attrs, range) = self.attributes_at(loc)?;
        let start = range.start.max(limit.start);
        let end = range.end.min(limit.end);
        Some((attrs, start..end))
    }

    /// Extract a sub-range `[start, start + len)` as a new `AttrRuns`.
    pub fn slice(&self, start: usize, len: usize) -> Self {
        if len == 0 {
            return Self::new(0);
        }
        let end = start + len;
        let mut out = Vec::new();
        let mut pos = 0;
        for run in &self.runs {
            let r_end = pos + run.len;
            if r_end > start && pos < end {
                let lo = start.max(pos);
                let hi = end.min(r_end);
                out.push(Run { len: hi - lo, attrs: run.attrs.clone() });
            }
            pos = r_end;
            if pos >= end {
                break;
            }
        }
        Self { runs: out }
    }

    /// Set or replace attributes over `[start, start + len)`.
    pub fn set_attributes(
        &mut self,
        start: usize,
        len: usize,
        new_attrs: &[(Vec<u16>, V)],
        clear_other: bool,
        eq: impl Fn(&V, &V) -> bool,
    ) {
        if len == 0 {
            return;
        }
        let end = start + len;
        self.split_at(start);
        self.split_at(end);

        let mut pos = 0;
        for run in &mut self.runs {
            let r_end = pos + run.len;
            if pos >= start && r_end <= end {
                if clear_other {
                    run.attrs = new_attrs.to_vec();
                } else {
                    for (k, v) in new_attrs {
                        if let Some(slot) = run.attrs.iter_mut().find(|(ek, _)| ek == k) {
                            slot.1 = v.clone();
                        } else {
                            run.attrs.push((k.clone(), v.clone()));
                        }
                    }
                }
            }
            pos = r_end;
        }
        self.coalesce(&eq);
    }

    /// Set a single attribute `(key, value)` over `[start, start + len)`.
    pub fn set_attribute(&mut self, start: usize, len: usize, key: Vec<u16>, value: V, eq: impl Fn(&V, &V) -> bool) {
        self.set_attributes(start, len, &[(key, value)], false, eq);
    }

    /// Remove `key` over `[start, start + len)`.
    pub fn remove_attribute(&mut self, start: usize, len: usize, key: &[u16], eq: impl Fn(&V, &V) -> bool) {
        if len == 0 {
            return;
        }
        let end = start + len;
        self.split_at(start);
        self.split_at(end);

        let mut pos = 0;
        for run in &mut self.runs {
            let r_end = pos + run.len;
            if pos >= start
                && r_end <= end
                && let Some(idx) = run.attrs.iter().position(|(k, _)| k.as_slice() == key)
            {
                run.attrs.remove(idx);
            }
            pos = r_end;
        }
        self.coalesce(&eq);
    }

    /// Replace `[start, start + len)` with `new_len` units bearing `inherited`.
    pub fn replace_range(
        &mut self,
        start: usize,
        len: usize,
        new_len: usize,
        inherited: &[(Vec<u16>, V)],
        eq: impl Fn(&V, &V) -> bool,
    ) {
        let mut replacement = Vec::new();
        if new_len > 0 {
            replacement.push(Run { len: new_len, attrs: inherited.to_vec() });
        }
        self.replace_with_runs(start, len, replacement, eq);
    }

    /// Replace `[start, start + len)` with a sequence of runs.
    pub fn replace_with_runs(
        &mut self,
        start: usize,
        len: usize,
        replacement: Vec<Run<V>>,
        eq: impl Fn(&V, &V) -> bool,
    ) {
        let end = start + len;
        self.split_at(start);
        self.split_at(end);

        let mut out = Vec::with_capacity(self.runs.len() + replacement.len());
        let mut pos = 0;
        let mut inserted = false;

        for run in self.runs.drain(..) {
            let r_end = pos + run.len;
            if r_end <= start {
                out.push(run);
            } else if pos >= end {
                if !inserted {
                    out.extend(replacement.iter().filter(|r| r.len > 0).cloned());
                    inserted = true;
                }
                out.push(run);
            } else if !inserted {
                out.extend(replacement.iter().filter(|r| r.len > 0).cloned());
                inserted = true;
            }
            pos = r_end;
        }
        if !inserted {
            out.extend(replacement.into_iter().filter(|r| r.len > 0));
        }
        self.runs = out;
        self.coalesce(&eq);
    }

    /// The attributes inherited when replacing `[start, start + len)` via
    /// `CFAttributedStringReplaceString`.
    pub fn inherited_attributes(&self, start: usize, len: usize) -> Vec<(Vec<u16>, V)> {
        let total = self.total_len();
        if total == 0 {
            return Vec::new();
        }
        if len > 0 || start < total {
            let idx = start.min(total - 1);
            self.attributes_at(idx).map(|(a, _)| a.to_vec()).unwrap_or_default()
        } else {
            self.attributes_at(total - 1).map(|(a, _)| a.to_vec()).unwrap_or_default()
        }
    }

    /// Split any run that strictly spans `offset`.
    fn split_at(&mut self, offset: usize) {
        let mut pos = 0;
        for i in 0..self.runs.len() {
            let r_len = self.runs[i].len;
            let r_end = pos + r_len;
            if offset > pos && offset < r_end {
                let left_len = offset - pos;
                let right_len = r_end - offset;
                let right_attrs = self.runs[i].attrs.clone();
                self.runs[i].len = left_len;
                self.runs.insert(i + 1, Run { len: right_len, attrs: right_attrs });
                return;
            }
            pos = r_end;
        }
    }

    /// Merge adjacent runs with identical attribute sets.
    fn coalesce(&mut self, eq: &impl Fn(&V, &V) -> bool) {
        let mut i = 0;
        while i + 1 < self.runs.len() {
            if attrs_equal(&self.runs[i].attrs, &self.runs[i + 1].attrs, eq) {
                let add = self.runs.remove(i + 1).len;
                self.runs[i].len += add;
            } else {
                i += 1;
            }
        }
    }

    /// Structural equality using `eq` for attribute values.
    pub fn eq_with(&self, other: &Self, eq: impl Fn(&V, &V) -> bool) -> bool {
        if self.runs.len() != other.runs.len() {
            return false;
        }
        self.runs.iter().zip(&other.runs).all(|(a, b)| a.len == b.len && attrs_equal(&a.attrs, &b.attrs, &eq))
    }
}

fn lookup_key<'a, V>(attrs: &'a [(Vec<u16>, V)], key: &[u16]) -> Option<&'a V> {
    attrs.iter().find(|(k, _)| k.as_slice() == key).map(|(_, v)| v)
}

fn opt_eq<V>(a: Option<&V>, b: Option<&V>, eq: &impl Fn(&V, &V) -> bool) -> bool {
    match (a, b) {
        (Some(x), Some(y)) => eq(x, y),
        (None, None) => true,
        _ => false,
    }
}

fn attrs_equal<V>(a: &[(Vec<u16>, V)], b: &[(Vec<u16>, V)], eq: &impl Fn(&V, &V) -> bool) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().all(|(k, v)| lookup_key(b, k).is_some_and(|ov| eq(v, ov)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    #[test]
    fn set_coalesce_and_lookup() {
        let mut runs = AttrRuns::<i32>::new(10);
        let eq = |a: &i32, b: &i32| a == b;

        runs.set_attribute(0, 5, key("font"), 1, eq);
        runs.set_attribute(5, 5, key("font"), 1, eq);
        assert_eq!(runs.runs().len(), 1);

        let (v, range) = runs.attribute_at(3, &key("font"), 0..10, eq).unwrap();
        assert_eq!(v, Some(&1));
        assert_eq!(range, 0..10);

        runs.set_attribute(2, 4, key("font"), 2, eq);
        assert_eq!(runs.runs().len(), 3);

        let (v, range) = runs.attribute_at(3, &key("font"), 0..10, eq).unwrap();
        assert_eq!(v, Some(&2));
        assert_eq!(range, 2..6);

        let (_, limited) = runs.attribute_at(3, &key("font"), 3..5, eq).unwrap();
        assert_eq!(limited, 3..5);
    }

    #[test]
    fn replace_and_remove() {
        let mut runs = AttrRuns::<i32>::new(8);
        let eq = |a: &i32, b: &i32| a == b;
        runs.set_attribute(0, 8, key("color"), 7, eq);
        runs.set_attribute(2, 3, key("bold"), 1, eq);

        let inherited = runs.inherited_attributes(3, 2);
        runs.replace_range(3, 2, 4, &inherited, eq);
        assert_eq!(runs.total_len(), 10);

        let (bold, range) = runs.attribute_at(4, &key("bold"), 0..10, eq).unwrap();
        assert_eq!(bold, Some(&1));
        assert_eq!(range, 2..7);

        runs.remove_attribute(0, 10, &key("bold"), eq);
        assert_eq!(runs.runs().len(), 1);
    }

    #[test]
    fn slice_and_replace_with_runs() {
        let mut a = AttrRuns::<i32>::new(6);
        let eq = |x: &i32, y: &i32| x == y;
        a.set_attribute(0, 3, key("k"), 10, eq);
        a.set_attribute(3, 3, key("k"), 20, eq);

        let sub = a.slice(2, 3);
        assert_eq!(sub.total_len(), 3);
        assert_eq!(sub.attribute_at(0, &key("k"), 0..3, eq).unwrap().0, Some(&10));
        assert_eq!(sub.attribute_at(1, &key("k"), 0..3, eq).unwrap().0, Some(&20));

        let mut b = AttrRuns::<i32>::new(4);
        b.set_attribute(0, 4, key("k"), 99, eq);
        b.replace_with_runs(1, 2, sub.runs().to_vec(), eq);
        assert_eq!(b.total_len(), 5);
        assert_eq!(b.attribute_at(0, &key("k"), 0..5, eq).unwrap().0, Some(&99));
        assert_eq!(b.attribute_at(1, &key("k"), 0..5, eq).unwrap().0, Some(&10));
        assert_eq!(b.attribute_at(2, &key("k"), 0..5, eq).unwrap().0, Some(&20));
        assert_eq!(b.attribute_at(4, &key("k"), 0..5, eq).unwrap().0, Some(&99));
    }
}
