//! Transposition table: remembers searched positions, one entry per slot.

use crate::board::Move;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Bound {
    #[default]
    None,
    Exact,
    /// The real score is at least this.
    Lower,
    /// The real score is at most this.
    Upper,
}

#[derive(Clone, Copy, Default)]
pub struct Entry {
    pub key: u64,
    pub mv: Move,
    pub score: i16,
    pub depth: i8,
    pub bound: Bound,
}

pub struct Table {
    entries: Vec<Entry>,
}

impl Table {
    pub fn new(megabytes: usize) -> Self {
        let n = (megabytes << 20) / std::mem::size_of::<Entry>();
        Table { entries: vec![Entry::default(); n.max(1)] }
    }

    pub fn clear(&mut self) {
        self.entries.fill(Entry::default());
    }

    #[inline]
    fn slot(&self, key: u64) -> usize {
        ((key as u128 * self.entries.len() as u128) >> 64) as usize
    }

    /// Asks the processor to start loading the entry for `key`, without waiting for it.
    #[inline]
    pub fn prefetch(&self, key: u64) {
        #[cfg(target_arch = "x86_64")]
        // SAFETY: `slot` is always inside the table, and a prefetch never faults.
        unsafe {
            use std::arch::x86_64::{_mm_prefetch, _MM_HINT_T0};
            _mm_prefetch::<_MM_HINT_T0>(self.entries.as_ptr().add(self.slot(key)).cast());
        }
        #[cfg(not(target_arch = "x86_64"))]
        let _ = key;
    }

    #[inline]
    pub fn get(&self, key: u64) -> Option<Entry> {
        let e = self.entries[self.slot(key)];
        (e.key == key && e.bound != Bound::None).then_some(e)
    }

    #[inline]
    pub fn put(&mut self, entry: Entry) {
        let slot = self.slot(entry.key);
        self.entries[slot] = entry;
    }
}
