//! Clean-room Emacs-style kill ring backing AppKit's private kill-ring API
//! (`_NSInitializeKillRing`, `_NSNewKillRingSequence`, `_NSAppendToKillRing`,
//! `_NSSetKillRingToYankedState`, `_NSYankFromKillRing`).

use alloc::string::String;
use alloc::vec::Vec;

#[derive(Debug, Clone)]
pub struct KillRing {
    capacity: usize,
    entries: Vec<String>,
    cursor: usize,
    in_sequence: bool,
    yanked: bool,
}

impl Default for KillRing {
    fn default() -> Self {
        Self::new(16)
    }
}

impl KillRing {
    pub fn new(capacity: usize) -> Self {
        Self { capacity: capacity.max(1), entries: Vec::new(), cursor: 0, in_sequence: false, yanked: false }
    }

    /// `_NSInitializeKillRing`.
    pub fn initialize(&mut self) {
        self.entries.clear();
        self.cursor = 0;
        self.in_sequence = false;
        self.yanked = false;
    }

    /// `_NSNewKillRingSequence`.
    pub fn new_sequence(&mut self) {
        self.in_sequence = true;
        self.yanked = false;
    }

    /// `_NSAppendToKillRing`.
    /// When a sequence is active and there is an existing head entry, appends
    /// to it; otherwise starts a new entry at the front of the ring.
    pub fn append(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        if self.in_sequence
            && let Some(head) = self.entries.first_mut()
        {
            head.push_str(text);
            self.cursor = 0;
            self.yanked = false;
            return;
        }
        self.entries.insert(0, String::from(text));
        if self.entries.len() > self.capacity {
            self.entries.pop();
        }
        self.cursor = 0;
        self.in_sequence = true;
        self.yanked = false;
    }

    /// `_NSSetKillRingToYankedState`.
    pub fn set_yanked_state(&mut self) {
        self.in_sequence = false;
        self.yanked = true;
    }

    /// `_NSYankFromKillRing`.
    pub fn yank(&mut self) -> Option<&str> {
        if self.entries.is_empty() {
            return None;
        }
        if self.yanked {
            self.cursor = (self.cursor + 1) % self.entries.len();
        } else {
            self.cursor = 0;
        }
        self.in_sequence = false;
        self.yanked = false;
        self.entries.get(self.cursor).map(String::as_str)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sequence_append_and_yank_cycle() {
        let mut ring = KillRing::new(4);
        assert_eq!(ring.yank(), None);

        ring.append("hello");
        ring.append(" world");
        assert_eq!(ring.len(), 1);
        assert_eq!(ring.yank(), Some("hello world"));

        ring.new_sequence();
        // Calling set_yanked_state resets sequence and marks yanked
        ring.set_yanked_state();
        ring.append("second");
        assert_eq!(ring.len(), 2);
        assert_eq!(ring.yank(), Some("second"));

        ring.set_yanked_state();
        assert_eq!(ring.yank(), Some("hello world"));
        ring.set_yanked_state();
        assert_eq!(ring.yank(), Some("second"));

        ring.initialize();
        assert!(ring.is_empty());
        assert_eq!(ring.yank(), None);
    }
}
