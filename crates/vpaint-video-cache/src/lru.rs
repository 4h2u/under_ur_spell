//! Byte-budgeted O(1) LRU cache implemented without `unsafe`.

use std::collections::HashMap;
use std::hash::Hash;

struct Entry<K, V> {
    key: K,
    value: V,
    size_bytes: usize,
    prev: Option<usize>,
    next: Option<usize>,
}

/// Least-recently-used cache enforcing a strict byte quota.
pub struct BudgetLru<K: Eq + Hash + Clone, V> {
    entries: Vec<Option<Entry<K, V>>>,
    free: Vec<usize>,
    map: HashMap<K, usize>,
    head: Option<usize>,
    tail: Option<usize>,
    bytes_used: usize,
    max_bytes: usize,
    hits: u64,
    misses: u64,
    evictions: u64,
}

impl<K: Eq + Hash + Clone, V> BudgetLru<K, V> {
    /// Creates an empty LRU cache capped at `max_bytes`.
    pub fn new(max_bytes: usize) -> Self {
        Self {
            entries: Vec::new(),
            free: Vec::new(),
            map: HashMap::new(),
            head: None,
            tail: None,
            bytes_used: 0,
            max_bytes,
            hits: 0,
            misses: 0,
            evictions: 0,
        }
    }

    /// Inserts or replaces `key`, evicting least-recently-used entries until under budget.
    ///
    /// Items individually larger than `max_bytes` are skipped (and any previous value
    /// for `key` is removed so stale data is not retained).
    pub fn insert(&mut self, key: K, value: V, size_bytes: usize) {
        if size_bytes > self.max_bytes {
            let _ = self.remove(&key);
            return;
        }

        if self.map.contains_key(&key) {
            let _ = self.remove(&key);
        }

        while self.bytes_used.saturating_add(size_bytes) > self.max_bytes {
            let Some(tail_idx) = self.tail else {
                break;
            };
            self.evict_index(tail_idx);
        }

        let idx = if let Some(reused) = self.free.pop() {
            self.entries[reused] = Some(Entry {
                key: key.clone(),
                value,
                size_bytes,
                prev: None,
                next: None,
            });
            reused
        } else {
            let idx = self.entries.len();
            self.entries.push(Some(Entry {
                key: key.clone(),
                value,
                size_bytes,
                prev: None,
                next: None,
            }));
            idx
        };

        self.map.insert(key, idx);
        self.push_front(idx);
        self.bytes_used += size_bytes;
    }

    /// Looks up `key`, promoting it to MRU and updating hit/miss counters.
    pub fn get(&mut self, key: &K) -> Option<&V> {
        let Some(&idx) = self.map.get(key) else {
            self.misses += 1;
            return None;
        };
        self.hits += 1;
        self.move_to_front(idx);
        self.entries[idx].as_ref().map(|e| &e.value)
    }

    /// Looks up `key` without modifying recency order or hit/miss statistics.
    pub fn peek(&self, key: &K) -> Option<&V> {
        let &idx = self.map.get(key)?;
        self.entries[idx].as_ref().map(|e| &e.value)
    }

    /// Removes and returns the value associated with `key`, if present.
    pub fn remove(&mut self, key: &K) -> Option<V> {
        let idx = self.map.remove(key)?;
        self.unlink(idx);
        let entry = self.entries[idx].take()?;
        self.bytes_used -= entry.size_bytes;
        self.free.push(idx);
        Some(entry.value)
    }

    /// Removes all entries whose keys satisfy `pred`, returning how many were removed.
    pub fn invalidate_matching<F: Fn(&K) -> bool>(&mut self, pred: F) -> usize {
        let mut to_remove = Vec::new();
        let mut cursor = self.head;
        while let Some(idx) = cursor {
            let entry = self.entries[idx].as_ref().expect("live node");
            if pred(&entry.key) {
                to_remove.push(entry.key.clone());
            }
            cursor = entry.next;
        }
        let count = to_remove.len();
        for key in to_remove {
            let _ = self.remove(&key);
        }
        count
    }

    /// Removes all cached entries and resets `bytes_used` to zero.
    pub fn clear(&mut self) {
        self.entries.clear();
        self.free.clear();
        self.map.clear();
        self.head = None;
        self.tail = None;
        self.bytes_used = 0;
    }

    #[inline]
    pub fn bytes_used(&self) -> usize {
        self.bytes_used
    }

    #[inline]
    pub fn max_bytes(&self) -> usize {
        self.max_bytes
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.map.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    #[inline]
    pub fn hits(&self) -> u64 {
        self.hits
    }

    #[inline]
    pub fn misses(&self) -> u64 {
        self.misses
    }

    #[inline]
    pub fn evictions(&self) -> u64 {
        self.evictions
    }

    /// Fraction of `get` calls that hit (`0.0` if no lookups have occurred).
    pub fn hit_rate(&self) -> f64 {
        let total = self.hits + self.misses;
        if total == 0 {
            0.0
        } else {
            self.hits as f64 / total as f64
        }
    }

    fn evict_index(&mut self, idx: usize) {
        self.unlink(idx);
        if let Some(entry) = self.entries[idx].take() {
            self.map.remove(&entry.key);
            self.bytes_used -= entry.size_bytes;
            self.free.push(idx);
            self.evictions += 1;
        }
    }

    fn unlink(&mut self, idx: usize) {
        let (prev, next) = {
            let entry = self.entries[idx].as_mut().expect("linked node");
            let pair = (entry.prev, entry.next);
            entry.prev = None;
            entry.next = None;
            pair
        };

        if let Some(p) = prev {
            self.entries[p].as_mut().expect("prev node").next = next;
        } else {
            self.head = next;
        }

        if let Some(n) = next {
            self.entries[n].as_mut().expect("next node").prev = prev;
        } else {
            self.tail = prev;
        }
    }

    fn push_front(&mut self, idx: usize) {
        let old_head = self.head;
        {
            let entry = self.entries[idx].as_mut().expect("new head node");
            entry.prev = None;
            entry.next = old_head;
        }
        if let Some(h) = old_head {
            self.entries[h].as_mut().expect("old head node").prev = Some(idx);
        } else {
            self.tail = Some(idx);
        }
        self.head = Some(idx);
    }

    fn move_to_front(&mut self, idx: usize) {
        if self.head == Some(idx) {
            return;
        }
        self.unlink(idx);
        self.push_front(idx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evicts_oldest_and_respects_mru_promotion() {
        let mut lru = BudgetLru::new(100);
        lru.insert("a", 1, 40);
        lru.insert("b", 2, 40);
        assert_eq!(lru.bytes_used(), 80);

        // Touch "a" so "b" becomes LRU.
        assert_eq!(lru.get(&"a"), Some(&1));
        assert_eq!(lru.peek(&"b"), Some(&2)); // does not promote "b"

        // Inserting 40 bytes must evict "b", keeping "a" and "c".
        lru.insert("c", 3, 40);
        assert_eq!(lru.len(), 2);
        assert_eq!(lru.bytes_used(), 80);
        assert_eq!(lru.evictions(), 1);
        assert!(lru.peek(&"b").is_none());
        assert_eq!(lru.peek(&"a"), Some(&1));
        assert_eq!(lru.peek(&"c"), Some(&3));
    }

    #[test]
    fn skips_oversized_items_and_replaces_existing_keys() {
        let mut lru = BudgetLru::new(100);
        lru.insert("big", 99, 101);
        assert!(lru.is_empty());
        assert_eq!(lru.bytes_used(), 0);
        assert_eq!(lru.evictions(), 0);

        lru.insert("x", 10, 60);
        lru.insert("x", 20, 50);
        assert_eq!(lru.len(), 1);
        assert_eq!(lru.bytes_used(), 50);
        assert_eq!(lru.get(&"x"), Some(&20));

        // Replacing with an oversized item drops the stale entry.
        lru.insert("x", 30, 200);
        assert!(lru.is_empty());
        assert_eq!(lru.bytes_used(), 0);
    }

    #[test]
    fn hit_rate_and_invalidation_work() {
        let mut lru = BudgetLru::new(200);
        assert_eq!(lru.hit_rate(), 0.0);

        lru.insert((1u64, 0u64), "m1f0", 10);
        lru.insert((1, 1), "m1f1", 10);
        lru.insert((2, 0), "m2f0", 10);

        assert_eq!(lru.get(&(1, 0)), Some(&"m1f0"));
        assert_eq!(lru.get(&(9, 9)), None);
        assert_eq!(lru.hits(), 1);
        assert_eq!(lru.misses(), 1);
        assert!((lru.hit_rate() - 0.5).abs() < 1e-12);

        let removed = lru.invalidate_matching(|(media_id, _)| *media_id == 1);
        assert_eq!(removed, 2);
        assert_eq!(lru.len(), 1);
        assert_eq!(lru.bytes_used(), 10);

        lru.clear();
        assert!(lru.is_empty());
        assert_eq!(lru.bytes_used(), 0);
    }
}
