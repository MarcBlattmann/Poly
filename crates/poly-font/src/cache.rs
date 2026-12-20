//! A glyph cache: rendered bitmaps keyed by font, size, glyph, subpixel
//! offset and mode, with a byte budget and least-recently-used eviction.

use crate::font::{Font, GlyphId};
use crate::math::floor;
use crate::render::{Bitmap, RenderMode, render_glyph};
use alloc::vec;
use alloc::vec::Vec;

/// How many subpixel positions a glyph is rendered at: pen positions are
/// rounded to quarters of a pixel.
pub const SUBPIXEL_STEPS: u8 = 4;

/// Split a pen x position into a whole pixel and a subpixel step
/// (`0..SUBPIXEL_STEPS`), rounding to the nearest step.
pub fn quantize(x: f32) -> (i32, u8) {
    let steps = f32::from(SUBPIXEL_STEPS);
    let q = floor(x * steps + 0.5);
    let whole = floor(q / steps);
    (whole as i32, (q - whole * steps) as u8)
}

/// What a cached bitmap is of. `font` is the caller's number for a font
/// (the cache does not look inside fonts to tell them apart); `size` is
/// in 1/64 pixel.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct GlyphKey {
    pub font: u32,
    pub size: u32,
    pub glyph: GlyphId,
    pub subpixel: u8,
    pub mode: RenderMode,
    /// Caller-defined style flags (e.g. GDI bilevel / synthetic bold / italic).
    pub style: u8,
}

impl GlyphKey {
    pub fn new(font: u32, size_px: f32, glyph: GlyphId, subpixel: u8, mode: RenderMode) -> GlyphKey {
        let size = (size_px.clamp(0.0, crate::render::MAX_SIZE_PX) * 64.0 + 0.5) as u32;
        GlyphKey { font, size, glyph, subpixel: subpixel % SUBPIXEL_STEPS, mode, style: 0 }
    }

    /// Tag this key with caller-defined style flags (so variants like
    /// synthetic bold, italic or bilevel share the same cache without colliding).
    pub fn with_style(mut self, style: u8) -> GlyphKey {
        self.style = style;
        self
    }

    /// The pixel size the key stands for.
    pub fn size_px(&self) -> f32 {
        self.size as f32 / 64.0
    }
}

#[inline]
fn hash_key(k: GlyphKey) -> usize {
    let a = (u64::from(k.font) << 32) | u64::from(k.size);
    let b = (u64::from(k.glyph.0) << 24)
        | (u64::from(k.subpixel) << 16)
        | (u64::from(k.mode as u8) << 8)
        | u64::from(k.style);
    let mut h = a.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ b.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    h = (h ^ (h >> 30)).wrapping_mul(0x94D0_49BB_1331_11EB);
    (h ^ (h >> 31)) as usize
}

const NONE: u32 = u32::MAX;

#[derive(Debug)]
struct Slot {
    key: GlyphKey,
    bitmap: Bitmap,
    /// More-recently-used neighbour (`NONE` at `head`).
    prev: u32,
    /// Less-recently-used neighbour (`NONE` at `tail`); when free, links the free list.
    next: u32,
}

/// Hit and miss counts, for tuning the budget.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CacheStats {
    pub hits: u64,
    pub misses: u64,
    pub evictions: u64,
}

/// Rendered glyphs, up to a budget of bitmap bytes.
///
/// Backed by an open-addressed hash table (linear probing with backward-shift
/// deletion) and an intrusive doubly-linked LRU list in a slot arena for O(1)
/// lookups, hits, insertions, and evictions.
#[derive(Debug)]
pub struct GlyphCache {
    slots: Vec<Slot>,
    /// Power-of-2 hash table mapping `hash_key(key)` -> slot index (`NONE` = empty).
    table: Vec<u32>,
    /// Most-recently-used slot index.
    head: u32,
    /// Least-recently-used slot index.
    tail: u32,
    /// Head of recycled slot free list.
    free_head: u32,
    count: usize,
    bytes: usize,
    budget: usize,
    stats: CacheStats,
}

/// What an entry costs beyond its pixels (key, bookkeeping).
const ENTRY_OVERHEAD: usize = 64;

impl GlyphCache {
    /// A cache holding up to about `budget` bytes of bitmaps.
    pub fn new(budget: usize) -> GlyphCache {
        GlyphCache {
            slots: Vec::new(),
            table: Vec::new(),
            head: NONE,
            tail: NONE,
            free_head: NONE,
            count: 0,
            bytes: 0,
            budget,
            stats: CacheStats::default(),
        }
    }

    pub fn len(&self) -> usize {
        self.count
    }

    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    /// Bytes held now.
    pub fn bytes(&self) -> usize {
        self.bytes
    }

    pub fn stats(&self) -> CacheStats {
        self.stats
    }

    /// Drop everything (for example after a font is unloaded).
    pub fn clear(&mut self) {
        self.slots.clear();
        self.table.clear();
        self.head = NONE;
        self.tail = NONE;
        self.free_head = NONE;
        self.count = 0;
        self.bytes = 0;
    }

    /// Drop the glyphs of one font.
    pub fn remove_font(&mut self, font: u32) {
        let mut cur = self.head;
        while cur != NONE {
            let next = self.slots[cur as usize].next;
            if self.slots[cur as usize].key.font == font {
                self.remove_slot(cur);
            }
            cur = next;
        }
    }

    /// The cached bitmap for `key`, rendering it from `font` on a miss.
    pub fn get(&mut self, font: &Font<'_>, key: GlyphKey) -> &Bitmap {
        let dx = f32::from(key.subpixel) / f32::from(SUBPIXEL_STEPS);
        self.get_or_render(key, || render_glyph(font, key.glyph, key.size_px(), dx, key.mode))
    }

    /// The cached bitmap for `key`, calling `render` on a miss.
    pub fn get_or_render(&mut self, key: GlyphKey, render: impl FnOnce() -> Bitmap) -> &Bitmap {
        if let Some(slot_idx) = self.find_slot(key) {
            self.stats.hits += 1;
            self.move_to_front(slot_idx);
            return &self.slots[slot_idx as usize].bitmap;
        }
        self.stats.misses += 1;
        let bitmap = render();
        let c = cost(&bitmap);
        // Make room first (the new entry is never the one evicted; one
        // bigger than the whole budget is still kept until the next
        // insertion).
        while self.bytes + c > self.budget && self.tail != NONE {
            let victim = self.tail;
            self.remove_slot(victim);
            self.stats.evictions += 1;
        }
        self.ensure_capacity();
        let slot_idx = self.alloc_slot(key, bitmap);
        self.bytes += c;
        self.count += 1;
        self.link_front(slot_idx);
        self.table_insert(key, slot_idx);
        &self.slots[slot_idx as usize].bitmap
    }

    #[inline]
    fn find_slot(&self, key: GlyphKey) -> Option<u32> {
        let len = self.table.len();
        if len == 0 {
            return None;
        }
        let mask = len - 1;
        let mut pos = hash_key(key) & mask;
        loop {
            let idx = self.table[pos];
            if idx == NONE {
                return None;
            }
            if self.slots[idx as usize].key == key {
                return Some(idx);
            }
            pos = (pos + 1) & mask;
        }
    }

    fn ensure_capacity(&mut self) {
        // Keep load factor <= 62.5% (count * 8 >= table.len() * 5).
        let cap = self.table.len();
        if cap == 0 || (self.count + 1) * 8 > cap * 5 {
            let new_cap = (cap * 2).max(64);
            let mut new_table = vec![NONE; new_cap];
            let mask = new_cap - 1;
            let mut cur = self.head;
            while cur != NONE {
                let k = self.slots[cur as usize].key;
                let mut pos = hash_key(k) & mask;
                while new_table[pos] != NONE {
                    pos = (pos + 1) & mask;
                }
                new_table[pos] = cur;
                cur = self.slots[cur as usize].next;
            }
            self.table = new_table;
        }
    }

    #[inline]
    fn table_insert(&mut self, key: GlyphKey, slot_idx: u32) {
        let mask = self.table.len() - 1;
        let mut pos = hash_key(key) & mask;
        while self.table[pos] != NONE {
            pos = (pos + 1) & mask;
        }
        self.table[pos] = slot_idx;
    }

    /// Backward-shift deletion from open-addressed table (keeps zero tombstones).
    fn table_remove(&mut self, key: GlyphKey, slot_idx: u32) {
        let len = self.table.len();
        if len == 0 {
            return;
        }
        let mask = len - 1;
        let mut pos = hash_key(key) & mask;
        loop {
            let idx = self.table[pos];
            if idx == NONE {
                return;
            }
            if idx == slot_idx {
                break;
            }
            pos = (pos + 1) & mask;
        }
        let mut hole = pos;
        let mut cur = (hole + 1) & mask;
        loop {
            let idx = self.table[cur];
            if idx == NONE {
                self.table[hole] = NONE;
                return;
            }
            let home = hash_key(self.slots[idx as usize].key) & mask;
            // Move `idx` back to `hole` iff `hole` lies cyclically in `[home, cur)`.
            let dist_cur = cur.wrapping_sub(home) & mask;
            let dist_hole = hole.wrapping_sub(home) & mask;
            if dist_hole < dist_cur {
                self.table[hole] = idx;
                hole = cur;
            }
            cur = (cur + 1) & mask;
        }
    }

    #[inline]
    fn alloc_slot(&mut self, key: GlyphKey, bitmap: Bitmap) -> u32 {
        if self.free_head != NONE {
            let idx = self.free_head;
            let s = &mut self.slots[idx as usize];
            self.free_head = s.next;
            s.key = key;
            s.bitmap = bitmap;
            s.prev = NONE;
            s.next = NONE;
            idx
        } else {
            let idx = self.slots.len() as u32;
            self.slots.push(Slot { key, bitmap, prev: NONE, next: NONE });
            idx
        }
    }

    #[inline]
    fn link_front(&mut self, idx: u32) {
        let old_head = self.head;
        self.slots[idx as usize].prev = NONE;
        self.slots[idx as usize].next = old_head;
        if old_head != NONE {
            self.slots[old_head as usize].prev = idx;
        } else {
            self.tail = idx;
        }
        self.head = idx;
    }

    #[inline]
    fn unlink(&mut self, idx: u32) {
        let prev = self.slots[idx as usize].prev;
        let next = self.slots[idx as usize].next;
        if prev != NONE {
            self.slots[prev as usize].next = next;
        } else {
            self.head = next;
        }
        if next != NONE {
            self.slots[next as usize].prev = prev;
        } else {
            self.tail = prev;
        }
    }

    #[inline]
    fn move_to_front(&mut self, idx: u32) {
        if self.head == idx {
            return;
        }
        self.unlink(idx);
        self.link_front(idx);
    }

    fn remove_slot(&mut self, idx: u32) {
        let key = self.slots[idx as usize].key;
        self.table_remove(key, idx);
        self.unlink(idx);
        let bm = core::mem::take(&mut self.slots[idx as usize].bitmap);
        self.bytes -= cost(&bm);
        self.count -= 1;
        self.slots[idx as usize].prev = NONE;
        self.slots[idx as usize].next = self.free_head;
        self.free_head = idx;
    }

    #[cfg(test)]
    fn contains_key(&self, key: &GlyphKey) -> bool {
        self.find_slot(*key).is_some()
    }
}

fn cost(b: &Bitmap) -> usize {
    b.data.len() + ENTRY_OVERHEAD
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testfont;

    #[test]
    fn quantizes_to_quarter_pixels() {
        assert_eq!(quantize(0.0), (0, 0));
        assert_eq!(quantize(0.3), (0, 1));
        assert_eq!(quantize(0.9), (1, 0));
        assert_eq!(quantize(2.6), (2, 2));
        assert_eq!(quantize(-0.25), (-1, 3));
        assert_eq!(quantize(-0.1), (0, 0));
    }

    #[test]
    fn caches_and_evicts_least_recently_used() {
        let data = testfont::build();
        let font = Font::parse(&data).unwrap();
        let key = |g: u16, sub: u8| GlyphKey::new(0, 16.0, GlyphId(g), sub, RenderMode::Gray);
        let first = font_bitmap_cost(&font, key(1, 0));
        let mut cache = GlyphCache::new(first * 2 + 10);
        let a = cache.get(&font, key(1, 0)).clone();
        assert_eq!(a, render_glyph(&font, GlyphId(1), 16.0, 0.0, RenderMode::Gray));
        assert_eq!(cache.get(&font, key(1, 0)), &a);
        assert_eq!(cache.stats(), CacheStats { hits: 1, misses: 1, evictions: 0 });
        // A different subpixel offset is a different bitmap.
        let b = cache.get(&font, key(1, 2)).clone();
        assert_ne!(a, b);
        assert_eq!(cache.len(), 2);
        // Touch (1, 0), then a third entry evicts (1, 2), the older one.
        cache.get(&font, key(1, 0));
        cache.get(&font, key(1, 1));
        assert_eq!(cache.stats().evictions, 1);
        assert!(cache.contains_key(&key(1, 0)));
        assert!(!cache.contains_key(&key(1, 2)));
        assert!(cache.bytes() <= first * 2 + 10 + first);
        cache.remove_font(0);
        assert!(cache.is_empty());
        assert_eq!(cache.bytes(), 0);
    }

    fn font_bitmap_cost(font: &Font<'_>, key: GlyphKey) -> usize {
        cost(&render_glyph(font, key.glyph, key.size_px(), 0.0, key.mode))
    }
}
