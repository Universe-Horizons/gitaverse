//! Open-addressing hash index from packed object ids to `u32` values. Port of
//! `graph/oid-index.ts`.

use gitaverse_domain::ObjectFormat;
use gitaverse_kernel::{AppError, Result};

use crate::typed::{idx, next_pow2};
use crate::types::oid_len;

/// Where a [`BorrowedOidIndex`] reads the key bytes of an entry it already holds.
///
/// [`CommitGraphStore`](crate::CommitGraphStore) passes its packed OID column, so the index
/// costs only its slot table (no second copy of the OIDs). The owner passes the source on every
/// call, so it may replace (grow) its buffer at any time.
pub trait OidKeySource {
    /// The owner's current key buffer.
    fn key_bytes(&self) -> &[u8];
    /// Byte offset of the key of the entry whose value is `value`.
    fn key_offset(&self, value: u32) -> usize;
}

const EMPTY: u32 = 0;
const MIN_SLOTS: usize = 16;
/// Grow when more than 4/5 of the slots are used (linear probing stays short below that).
const MAX_LOAD_NUM: usize = 4;
const MAX_LOAD_DEN: usize = 5;
/// Values are stored as `value + 1` so 0 can mark an empty slot.
const MAX_VALUE: u32 = u32::MAX - 1;

fn read_u32(bytes: &[u8], at: usize) -> u32 {
    let mut word = [0u8; 4];
    if let Some(src) = bytes.get(at..at + 4) {
        word.copy_from_slice(src);
    }
    u32::from_le_bytes(word)
}

/// Hash of an object id. OIDs are uniformly distributed, but a hostile repository can craft many
/// commits sharing a short prefix, so 8 bytes are mixed (murmur3 finaliser) instead of using the
/// first word alone.
fn hash_key(key: &[u8]) -> usize {
    let mut h = read_u32(key, 0) ^ read_u32(key, 4).wrapping_mul(0x9e37_79b1);
    h ^= h >> 16;
    h = h.wrapping_mul(0x85eb_ca6b);
    h ^= h >> 13;
    h = h.wrapping_mul(0xc2b2_ae35);
    h ^= h >> 16;
    idx(h)
}

/// The slot table shared by both index flavours (linear probing, power-of-two size).
#[derive(Debug, Clone)]
struct SlotTable {
    oid_len: usize,
    slots: Vec<u32>,
    mask: usize,
    size: usize,
}

impl SlotTable {
    fn new(format: ObjectFormat, capacity: usize) -> Self {
        let wanted = (capacity * MAX_LOAD_DEN).div_ceil(MAX_LOAD_NUM) + 1;
        let slots = next_pow2(wanted, MIN_SLOTS);
        Self {
            oid_len: oid_len(format),
            slots: vec![EMPTY; slots],
            mask: slots - 1,
            size: 0,
        }
    }

    fn key<'b>(&self, bytes: &'b [u8], offset: usize) -> Option<&'b [u8]> {
        bytes.get(offset..offset.checked_add(self.oid_len)?)
    }

    fn needs_growth(&self) -> bool {
        (self.size + 1) * MAX_LOAD_DEN > self.slots.len() * MAX_LOAD_NUM
    }

    /// Slot holding `key`, or the empty slot where it would be inserted. `offset_of(entry)` is
    /// where the key of a stored entry starts in `keys`.
    fn probe(&self, key: &[u8], keys: &[u8], offset_of: impl Fn(u32) -> usize) -> usize {
        let mut s = hash_key(key) & self.mask;
        loop {
            let entry = self.slots.get(s).copied().unwrap_or(EMPTY);
            if entry == EMPTY {
                return s;
            }
            let at = offset_of(entry);
            if keys.get(at..at + self.oid_len) == Some(key) {
                return s;
            }
            s = (s + 1) & self.mask;
        }
    }

    fn grow(&mut self, keys: &[u8], offset_of: impl Fn(u32) -> usize) {
        let mut slots = vec![EMPTY; self.slots.len() * 2];
        let mask = slots.len() - 1;
        for &entry in &self.slots {
            if entry == EMPTY {
                continue;
            }
            let at = offset_of(entry);
            let mut t = keys.get(at..at + self.oid_len).map_or(0, hash_key) & mask;
            while slots.get(t).is_some_and(|&v| v != EMPTY) {
                t = (t + 1) & mask;
            }
            if let Some(slot) = slots.get_mut(t) {
                *slot = entry;
            }
        }
        self.slots = slots;
        self.mask = mask;
    }

    fn set(&mut self, slot: usize, entry: u32) {
        if let Some(s) = self.slots.get_mut(slot) {
            *s = entry;
        }
    }

    fn get(&self, slot: usize) -> u32 {
        self.slots.get(slot).copied().unwrap_or(EMPTY)
    }

    fn bytes(&self) -> usize {
        self.slots.len() * 4
    }
}

fn check_insert(table: &SlotTable, bytes: &[u8], offset: usize, value: u32) -> Result<()> {
    if value > MAX_VALUE {
        return Err(AppError::internal("OidIndex: value out of range"));
    }
    if table.key(bytes, offset).is_none() {
        return Err(AppError::internal("OidIndex: key out of bounds"));
    }
    Ok(())
}

/// Open-addressing hash index from packed object ids (20 or 32 raw bytes) to `u32` values,
/// typically row numbers (linear probing, power-of-two table, load factor <= 0.8).
///
/// This is the standalone flavour: the index keeps its own packed copy of every inserted key.
/// [`BorrowedOidIndex`] reads the keys from their owner instead. Lookups allocate nothing.
/// There is no deletion; owners rebuild instead.
#[derive(Debug, Clone)]
pub struct OidIndex {
    table: SlotTable,
    /// Packed keys and their values, by entry number.
    own_keys: Vec<u8>,
    own_values: Vec<u32>,
}

impl OidIndex {
    /// An index for ids of `format`, sized so that `capacity` entries fit without growing.
    pub fn new(format: ObjectFormat, capacity: usize) -> Self {
        let table = SlotTable::new(format, capacity);
        let own = capacity.max(8);
        Self {
            own_keys: vec![0; own * table.oid_len],
            own_values: vec![0; own],
            table,
        }
    }

    /// Number of distinct keys.
    pub fn len(&self) -> usize {
        self.table.size
    }

    /// Whether the index holds no key.
    pub fn is_empty(&self) -> bool {
        self.table.size == 0
    }

    /// Bytes held by the slot table and the key and value copies.
    pub fn bytes(&self) -> usize {
        self.table.bytes() + self.own_keys.len() + self.own_values.len() * 4
    }

    /// Number of slots in the table (a power of two); exposed for growth tests and stats.
    pub fn slot_count(&self) -> usize {
        self.table.slots.len()
    }

    /// Maps the key at `bytes[offset .. offset + oid_len)` to `value`. Inserting a key that is
    /// already present replaces its value.
    ///
    /// # Errors
    ///
    /// `Internal` (a defect) when the key runs past the end of `bytes` or `value` is
    /// `u32::MAX`.
    pub fn insert(&mut self, bytes: &[u8], offset: usize, value: u32) -> Result<()> {
        check_insert(&self.table, bytes, offset, value)?;
        let len = self.table.oid_len;
        let Some(key) = self.table.key(bytes, offset) else {
            return Err(AppError::internal("OidIndex: key out of bounds"));
        };
        let offset_of = |entry: u32| idx(entry - 1) * len;
        if self.table.needs_growth() {
            self.table.grow(&self.own_keys, offset_of);
        }
        let slot = self.table.probe(key, &self.own_keys, offset_of);
        let existing = self.table.get(slot);
        if existing != EMPTY {
            if let Some(v) = self.own_values.get_mut(idx(existing - 1)) {
                *v = value;
            }
            return Ok(());
        }
        let entry = self.table.size;
        if entry >= self.own_values.len() {
            let cap = (self.own_values.len() * 2).max(8);
            self.own_keys.resize(cap * len, 0);
            self.own_values.resize(cap, 0);
        }
        if let Some(dst) = self.own_keys.get_mut(entry * len..(entry + 1) * len) {
            dst.copy_from_slice(key);
        }
        if let Some(v) = self.own_values.get_mut(entry) {
            *v = value;
        }
        let stored = u32::try_from(entry + 1)
            .map_err(|_| AppError::internal("OidIndex: too many entries"))?;
        self.table.set(slot, stored);
        self.table.size += 1;
        Ok(())
    }

    /// The value of the key at `bytes[offset ..]`, or `None` when it is absent (or the key would
    /// run past the end of `bytes`).
    pub fn find(&self, bytes: &[u8], offset: usize) -> Option<u32> {
        let key = self.table.key(bytes, offset)?;
        let len = self.table.oid_len;
        let entry = self
            .table
            .get(self.table.probe(key, &self.own_keys, |e| idx(e - 1) * len));
        if entry == EMPTY {
            return None;
        }
        self.own_values.get(idx(entry - 1)).copied()
    }

    /// Adds `delta` to every stored value.
    pub fn offset_values(&mut self, delta: u32) {
        if delta == 0 {
            return;
        }
        for v in self.own_values.iter_mut().take(self.table.size) {
            *v = v.wrapping_add(delta);
        }
    }
}

/// An [`OidIndex`] that borrows its keys: the value of an entry identifies its key in the
/// owner's buffer ([`OidKeySource::key_offset`]), so the index costs only its slot table.
///
/// The owner writes the key bytes before inserting, keeps them in place (or calls
/// [`offset_values`](Self::offset_values) after moving rows) and passes its key source on every
/// call.
#[derive(Debug, Clone)]
pub struct BorrowedOidIndex {
    table: SlotTable,
}

impl BorrowedOidIndex {
    /// An index for ids of `format`, sized so that `capacity` entries fit without growing.
    pub fn new(format: ObjectFormat, capacity: usize) -> Self {
        Self {
            table: SlotTable::new(format, capacity),
        }
    }

    /// Number of distinct keys.
    pub fn len(&self) -> usize {
        self.table.size
    }

    /// Whether the index holds no key.
    pub fn is_empty(&self) -> bool {
        self.table.size == 0
    }

    /// Bytes held by the slot table (the only thing this index owns).
    pub fn bytes(&self) -> usize {
        self.table.bytes()
    }

    /// Number of slots in the table (a power of two).
    pub fn slot_count(&self) -> usize {
        self.table.slots.len()
    }

    /// Maps the key at `bytes[offset .. offset + oid_len)` to `value`; `keys` must already hold
    /// that key at `keys.key_offset(value)`. Inserting a key that is already present replaces
    /// its value.
    ///
    /// # Errors
    ///
    /// `Internal` (a defect) when the key runs past the end of `bytes` or `value` is
    /// `u32::MAX`.
    pub fn insert<K: OidKeySource + ?Sized>(
        &mut self,
        keys: &K,
        bytes: &[u8],
        offset: usize,
        value: u32,
    ) -> Result<()> {
        check_insert(&self.table, bytes, offset, value)?;
        let Some(key) = self.table.key(bytes, offset) else {
            return Err(AppError::internal("OidIndex: key out of bounds"));
        };
        let offset_of = |entry: u32| keys.key_offset(entry - 1);
        if self.table.needs_growth() {
            self.table.grow(keys.key_bytes(), offset_of);
        }
        let slot = self.table.probe(key, keys.key_bytes(), offset_of);
        let existing = self.table.get(slot);
        self.table.set(slot, value + 1);
        if existing == EMPTY {
            self.table.size += 1;
        }
        Ok(())
    }

    /// The value of the key at `bytes[offset ..]`, or `None` when it is absent (or the key would
    /// run past the end of `bytes`).
    pub fn find<K: OidKeySource + ?Sized>(
        &self,
        keys: &K,
        bytes: &[u8],
        offset: usize,
    ) -> Option<u32> {
        let key = self.table.key(bytes, offset)?;
        let slot = self
            .table
            .probe(key, keys.key_bytes(), |e| keys.key_offset(e - 1));
        match self.table.get(slot) {
            EMPTY => None,
            entry => Some(entry - 1),
        }
    }

    /// Adds `delta` to every stored value (used by the store after shifting its rows on
    /// `prepend`). The owner must already have moved the keys accordingly.
    pub fn offset_values(&mut self, delta: u32) {
        if delta == 0 {
            return;
        }
        for v in &mut self.table.slots {
            if *v != EMPTY {
                *v = v.wrapping_add(delta);
            }
        }
    }
}

#[cfg(test)]
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    reason = "small test indices and counts"
)]
mod tests {
    use super::*;
    use crate::test_fixtures::oid_bytes_for;
    use gitaverse_kernel::ErrorCode;

    const SHA1: ObjectFormat = ObjectFormat::Sha1;
    const SHA256: ObjectFormat = ObjectFormat::Sha256;

    /// Keys that share their first 8 bytes (the hashed part): every one lands in the same chain.
    fn colliding_keys(n: usize, len: usize) -> Vec<Vec<u8>> {
        (0..n)
            .map(|i| {
                let mut k = vec![0xab; len];
                k[len - 1] = (i & 0xff) as u8;
                k[len - 2] = (i >> 8) as u8;
                k
            })
            .collect()
    }

    struct Packed<'a>(&'a [u8]);

    impl OidKeySource for Packed<'_> {
        fn key_bytes(&self) -> &[u8] {
            self.0
        }
        fn key_offset(&self, value: u32) -> usize {
            value as usize * 20
        }
    }

    #[test]
    fn finds_inserted_keys_and_reports_misses_as_none() {
        let mut idx = OidIndex::new(SHA1, 0);
        let keys: Vec<_> = ["a", "b", "c"]
            .iter()
            .map(|n| oid_bytes_for(n, SHA1))
            .collect();
        for (i, k) in keys.iter().enumerate() {
            idx.insert(k, 0, i as u32 * 10).unwrap();
        }
        for (i, k) in keys.iter().enumerate() {
            assert_eq!(idx.find(k, 0), Some(i as u32 * 10));
        }
        assert_eq!(idx.find(&oid_bytes_for("zzz", SHA1), 0), None);
        assert_eq!(idx.len(), 3);
        assert_ne!(idx.len(), 0);
    }

    #[test]
    fn reads_keys_at_an_offset_inside_a_larger_buffer() {
        let mut buf = vec![0u8; 3 * 32];
        buf[32..64].copy_from_slice(&oid_bytes_for("x", SHA256));
        let mut idx = OidIndex::new(SHA256, 4);
        idx.insert(&buf, 32, 7).unwrap();
        assert_eq!(idx.find(&oid_bytes_for("x", SHA256), 0), Some(7));
        assert_eq!(idx.find(&buf, 32), Some(7));
        assert_eq!(idx.find(&buf, 0), None);
        assert_eq!(idx.find(&buf, 80), None); // key would run past the end
        assert_eq!(idx.find(&buf, usize::MAX), None);
    }

    #[test]
    fn handles_keys_whose_hashed_prefix_collides() {
        for (format, len) in [(SHA1, 20), (SHA256, 32)] {
            let mut idx = OidIndex::new(format, 0);
            let keys = colliding_keys(300, len);
            for (i, k) in keys.iter().enumerate() {
                idx.insert(k, 0, i as u32).unwrap();
            }
            for (i, k) in keys.iter().enumerate() {
                assert_eq!(idx.find(k, 0), Some(i as u32));
            }
            let absent = &colliding_keys(301, len)[300];
            assert_eq!(idx.find(absent, 0), None);
        }
    }

    #[test]
    fn grows_the_table_and_keeps_every_key() {
        let mut idx = OidIndex::new(SHA1, 0);
        assert_eq!(idx.slot_count(), 16);
        let keys: Vec<_> = (0..5000)
            .map(|i| oid_bytes_for(&format!("k{i}"), SHA1))
            .collect();
        for (i, k) in keys.iter().enumerate() {
            idx.insert(k, 0, i as u32).unwrap();
        }
        assert!(idx.slot_count() as f64 >= 5000.0 / 0.8);
        assert!(idx.slot_count().is_power_of_two());
        for (i, k) in keys.iter().enumerate() {
            assert_eq!(idx.find(k, 0), Some(i as u32));
        }
        assert!(idx.bytes() > 5000 * 20);
    }

    #[test]
    fn sizes_the_table_from_the_capacity_hint_so_that_it_does_not_grow() {
        let mut idx = OidIndex::new(SHA1, 1000);
        let slots = idx.slot_count();
        for i in 0..1000 {
            idx.insert(&oid_bytes_for(&format!("k{i}"), SHA1), 0, i)
                .unwrap();
        }
        assert_eq!(idx.slot_count(), slots);
    }

    #[test]
    fn replaces_the_value_of_a_key_inserted_twice() {
        let mut idx = OidIndex::new(SHA1, 0);
        let k = oid_bytes_for("dup", SHA1);
        idx.insert(&k, 0, 1).unwrap();
        idx.insert(&k, 0, 2).unwrap();
        assert_eq!(idx.find(&k, 0), Some(2));
        assert_eq!(idx.len(), 1);
    }

    #[test]
    fn shifts_all_values_with_offset_values() {
        let mut idx = OidIndex::new(SHA1, 0);
        let keys: Vec<_> = ["a", "b"].iter().map(|n| oid_bytes_for(n, SHA1)).collect();
        for (i, k) in keys.iter().enumerate() {
            idx.insert(k, 0, i as u32).unwrap();
        }
        idx.offset_values(0);
        idx.offset_values(5);
        let found: Vec<_> = keys.iter().map(|k| idx.find(k, 0)).collect();
        assert_eq!(found, [Some(5), Some(6)]);
    }

    #[test]
    fn rejects_bad_arguments_as_defects() {
        let mut idx = OidIndex::new(SHA1, 0);
        let e = idx.insert(&[0u8; 19], 0, 1).unwrap_err();
        assert_eq!(e.code(), ErrorCode::Internal);
        assert!(idx.insert(&oid_bytes_for("a", SHA1), 0, u32::MAX).is_err());
        assert!(idx.insert(&oid_bytes_for("a", SHA1), 1, 0).is_err());
        assert_eq!(idx.len(), 0);
        let mut borrowed = BorrowedOidIndex::new(SHA1, 0);
        let buf = [0u8; 20];
        assert!(borrowed.insert(&Packed(&buf), &buf, 0, u32::MAX).is_err());
        assert!(borrowed.insert(&Packed(&buf), &buf, 1, 0).is_err());
    }

    #[test]
    fn reads_keys_from_the_owner_and_follows_a_replaced_buffer() {
        let mut buf = vec![0u8; 2 * 20];
        let mut idx = BorrowedOidIndex::new(SHA1, 2);
        buf[0..20].copy_from_slice(&oid_bytes_for("r0", SHA1));
        idx.insert(&Packed(&buf), &buf, 0, 0).unwrap();
        buf[20..40].copy_from_slice(&oid_bytes_for("r1", SHA1));
        idx.insert(&Packed(&buf), &buf, 20, 1).unwrap();
        let mut bigger = vec![0u8; 100 * 20];
        bigger[..40].copy_from_slice(&buf);
        let mut buf = bigger;
        for i in 2..100usize {
            buf[i * 20..(i + 1) * 20].copy_from_slice(&oid_bytes_for(&format!("r{i}"), SHA1));
            idx.insert(&Packed(&buf), &buf, i * 20, i as u32).unwrap();
        }
        for i in 0..100u32 {
            let key = oid_bytes_for(&format!("r{i}"), SHA1);
            assert_eq!(idx.find(&Packed(&buf), &key, 0), Some(i));
        }
        // Only the slot table is owned.
        assert_eq!(idx.bytes(), idx.slot_count() * 4);
        assert_eq!(idx.len(), 100);
        assert!(!idx.is_empty());
        assert!(BorrowedOidIndex::new(SHA1, 0).is_empty());
    }

    #[test]
    fn grows_past_four_fifths_load_and_accounts_for_its_key_copies() {
        let mut idx = OidIndex::new(SHA1, 0);
        assert!(idx.is_empty());
        // 16 slots, room for 8 key and value copies.
        assert_eq!(idx.bytes(), 16 * 4 + 8 * 20 + 8 * 4);
        let keys: Vec<_> = (0..13)
            .map(|i| oid_bytes_for(&format!("g{i}"), SHA1))
            .collect();
        for (i, k) in keys.iter().take(12).enumerate() {
            idx.insert(k, 0, i as u32).unwrap();
        }
        assert!(!idx.is_empty());
        // 12 keys fill 16 slots to 75%; the 9th key doubled the copies to 16.
        assert_eq!(idx.slot_count(), 16);
        assert_eq!(idx.bytes(), 16 * 4 + 16 * 20 + 16 * 4);
        // A 13th key would pass 80%: the table doubles before inserting it.
        idx.insert(&keys[12], 0, 12).unwrap();
        assert_eq!(idx.slot_count(), 32);
        assert_eq!(idx.bytes(), 32 * 4 + 16 * 20 + 16 * 4);
        // The largest value is u32::MAX - 1 (u32::MAX is reserved).
        idx.insert(&keys[0], 0, u32::MAX - 1).unwrap();
        assert_eq!(idx.find(&keys[0], 0), Some(u32::MAX - 1));
    }

    #[test]
    fn offset_values_after_the_owner_moved_its_rows() {
        let mut buf = vec![0u8; 4 * 20];
        let mut idx = BorrowedOidIndex::new(SHA1, 4);
        buf[0..20].copy_from_slice(&oid_bytes_for("a", SHA1));
        idx.insert(&Packed(&buf), &buf, 0, 0).unwrap();
        buf.copy_within(0..20, 40);
        idx.offset_values(0);
        idx.offset_values(2);
        assert_eq!(
            idx.find(&Packed(&buf), &oid_bytes_for("a", SHA1), 0),
            Some(2)
        );
        buf[40..60].copy_from_slice(&oid_bytes_for("a", SHA1));
        let snapshot = buf.clone();
        idx.insert(&Packed(&snapshot), &buf, 40, 2).unwrap();
        assert_eq!(idx.len(), 1);
    }
}
