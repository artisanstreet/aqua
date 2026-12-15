//! Hybrid dense set backed by a contiguous `Vec<T>` and an on-demand
//! `HashMap<T, usize>` index.
//!
//! Below [`INDEX_THRESHOLD`] items, storage is a plain `Vec<T>` with zero
//! hash-map allocation. Once the item count exceeds the threshold, a boxed
//! index map is built so membership checks, deduplicating inserts, and
//! `swap_remove` deletions run in `O(1)` amortized time while keeping
//! contiguous slice iteration (`as_slice`) for hot propagation paths.

use std::collections::HashMap;
use std::hash::Hash;

/// Maximum item count kept in inline linear-scan mode before promoting to a
/// hash index.
pub(crate) const INDEX_THRESHOLD: usize = 16;

pub(crate) struct IndexedSet<T> {
    items: Vec<T>,
    // Box keeps inline size to 32 bytes (vs 72 bytes) for unindexed small views.
    #[allow(clippy::box_collection)]
    index: Option<Box<HashMap<T, usize>>>,
}

impl<T> Default for IndexedSet<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> IndexedSet<T> {
    pub fn new() -> Self {
        Self {
            items: Vec::new(),
            index: None,
        }
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn as_slice(&self) -> &[T] {
        &self.items
    }

    pub fn iter(&self) -> std::slice::Iter<'_, T> {
        self.items.iter()
    }

    /// Drain all items out as a `Vec<T>` and reset this set to empty inline
    /// mode without per-item index updates.
    pub fn take(&mut self) -> Vec<T> {
        self.index = None;
        std::mem::take(&mut self.items)
    }

    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    #[cfg(test)]
    pub fn is_indexed(&self) -> bool {
        self.index.is_some()
    }
}

impl<T: Copy + Eq + Hash> IndexedSet<T> {
    #[cfg(test)]
    pub fn contains(&self, item: &T) -> bool {
        match &self.index {
            Some(map) => map.contains_key(item),
            None => self.items.contains(item),
        }
    }

    /// Insert `item` if not already present. Returns `true` when inserted.
    pub fn insert(&mut self, item: T) -> bool {
        if let Some(map) = &mut self.index {
            if map.contains_key(&item) {
                return false;
            }
            let pos = self.items.len();
            self.items.push(item);
            map.insert(item, pos);
            return true;
        }
        if self.items.contains(&item) {
            return false;
        }
        self.items.push(item);
        if self.items.len() > INDEX_THRESHOLD {
            self.promote();
        }
        true
    }

    /// Remove `item` using `swap_remove`. Returns `true` when present.
    pub fn remove(&mut self, item: &T) -> bool {
        if let Some(map) = &mut self.index {
            let Some(pos) = map.remove(item) else {
                return false;
            };
            self.items.swap_remove(pos);
            if let Some(&moved) = self.items.get(pos) {
                map.insert(moved, pos);
            }
            return true;
        }
        let Some(pos) = self.items.iter().position(|x| x == item) else {
            return false;
        };
        self.items.swap_remove(pos);
        true
    }

    fn promote(&mut self) {
        let mut map = HashMap::with_capacity(self.items.len());
        for (pos, &item) in self.items.iter().enumerate() {
            map.insert(item, pos);
        }
        self.index = Some(Box::new(map));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_invariants<T: Copy + Eq + Hash + std::fmt::Debug>(set: &IndexedSet<T>) {
        if let Some(map) = &set.index {
            assert_eq!(map.len(), set.items.len());
            for (pos, item) in set.items.iter().enumerate() {
                assert_eq!(map.get(item), Some(&pos), "stale index for {item:?}");
            }
        }
    }

    #[test]
    fn inline_mode_deduplicates_and_stays_unindexed_up_to_threshold() {
        let mut set = IndexedSet::new();
        assert!(set.is_empty());
        assert!(!set.is_indexed());

        for i in 0..INDEX_THRESHOLD {
            assert!(set.insert(i as u32));
            assert!(!set.insert(i as u32), "duplicate insert must return false");
        }

        assert_eq!(set.len(), INDEX_THRESHOLD);
        assert!(!set.is_indexed());
        for i in 0..INDEX_THRESHOLD {
            assert!(set.contains(&(i as u32)));
        }
        assert!(!set.contains(&(INDEX_THRESHOLD as u32)));

        // Removing in inline mode works and handles missing items.
        assert!(set.remove(&0));
        assert!(!set.remove(&0));
        assert!(set.remove(&((INDEX_THRESHOLD - 1) as u32)));
        assert_eq!(set.len(), INDEX_THRESHOLD - 2);
        assert!(!set.is_indexed());
    }

    #[test]
    fn promotes_above_threshold_and_maintains_swap_remove_index() {
        let mut set = IndexedSet::new();
        let total = INDEX_THRESHOLD * 4;
        for i in 0..total {
            assert!(set.insert(i as u32));
            if i < INDEX_THRESHOLD {
                assert!(!set.is_indexed());
            } else {
                assert!(set.is_indexed());
            }
            assert_invariants(&set);
        }

        // Duplicate inserts in indexed mode are rejected.
        for i in 0..total {
            assert!(!set.insert(i as u32));
        }
        assert_eq!(set.len(), total);
        assert_invariants(&set);

        // Remove first, middle, last, missing, and remaining elements.
        assert!(!set.remove(&(total as u32 + 1)));
        assert!(set.remove(&0));
        assert_invariants(&set);
        assert!(set.remove(&((total / 2) as u32)));
        assert_invariants(&set);
        assert!(set.remove(&((total - 1) as u32)));
        assert_invariants(&set);

        // Remove all remaining items in forward order.
        for i in 1..(total - 1) {
            if i == total / 2 {
                assert!(!set.remove(&(i as u32)));
            } else {
                assert!(set.remove(&(i as u32)));
            }
            assert_invariants(&set);
        }
        assert!(set.is_empty());
        assert_invariants(&set);
    }

    #[test]
    fn remove_all_in_reverse_and_interleaved_orders() {
        let mut set = IndexedSet::new();
        let n = 128u32;
        for i in 0..n {
            assert!(set.insert(i));
        }
        assert!(set.is_indexed());

        // Remove evens from back to front, then odds from front to back.
        for i in (0..n).step_by(2).rev() {
            assert!(set.remove(&i));
            assert!(!set.contains(&i));
            assert_invariants(&set);
        }
        for i in (1..n).step_by(2) {
            assert!(set.remove(&i));
            assert!(!set.contains(&i));
            assert_invariants(&set);
        }
        assert!(set.is_empty());
    }

    #[test]
    fn take_drains_and_resets_to_inline_mode() {
        let mut set = IndexedSet::new();
        for i in 0..50u64 {
            assert!(set.insert(i));
        }
        assert!(set.is_indexed());
        assert_eq!(set.as_slice().len(), 50);

        let mut drained = set.take();
        drained.sort_unstable();
        assert_eq!(drained, (0..50u64).collect::<Vec<_>>());
        assert!(set.is_empty());
        assert!(!set.is_indexed());
        assert!(!set.remove(&0));

        // Reusing after take starts back in inline mode.
        for i in 0..INDEX_THRESHOLD as u64 {
            assert!(set.insert(i));
        }
        assert!(!set.is_indexed());
        assert!(set.insert(INDEX_THRESHOLD as u64));
        assert!(set.is_indexed());
        assert_invariants(&set);
    }
}
