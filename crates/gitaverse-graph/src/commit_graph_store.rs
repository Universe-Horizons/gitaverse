//! The columnar commit graph store. Port of `graph/commit-graph-store.ts`.

use std::collections::HashMap;

use gitaverse_domain::{ObjectFormat, Oid};
use gitaverse_kernel::{AppError, Result};

use crate::author_table::AuthorTable;
use crate::oid_index::{BorrowedOidIndex, OidIndex, OidKeySource};
use crate::typed::{NO_ROW, idx, row32};
use crate::types::{ColumnarBatch, oid_len};

/// Read-only view of a commit graph: rows in display order (row 0 is the newest), each with its
/// OID, parents, interned author, author time, subject and merge flag.
///
/// Every row accessor takes a row number `0 <= i < len()`; anything else is a defect and
/// returns `Err` with `ErrorCode::Internal`. The view is what layouts, decorators and services
/// see; only the owner of the concrete store mutates it.
pub trait GraphStoreView: Send + Sync {
    /// Number of loaded rows.
    fn len(&self) -> usize;

    /// Whether no row is loaded.
    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Object format of the ids (20 or 32 raw bytes).
    fn object_format(&self) -> ObjectFormat;

    /// Row of `oid`, or `None` when it is not loaded.
    fn index_of(&self, oid: &Oid) -> Option<usize>;

    /// Row of the raw object id `oid`, or `None` when it is not loaded (or has the wrong length).
    fn index_of_bytes(&self, oid: &[u8]) -> Option<usize>;

    /// Object id of row `i`.
    ///
    /// # Errors
    ///
    /// `Internal` when `i` is out of range.
    fn oid_at(&self, i: usize) -> Result<Oid>;

    /// Parent rows of row `i`, first parent first. A parent that is not loaded (yet) is
    /// [`UNLOADED_ROW`](crate::UNLOADED_ROW); it is filled in when a later batch loads it.
    ///
    /// # Errors
    ///
    /// `Internal` when `i` is out of range.
    fn parents_of(&self, i: usize) -> Result<&[u32]>;

    /// Object id of parent `slot` of row `i`, whether or not that parent is loaded.
    ///
    /// An incremental layout needs it to recognise two lines heading to the same
    /// not-yet-loaded parent.
    ///
    /// # Errors
    ///
    /// `Internal` when `i` is out of range or the row has no parent `slot`.
    fn parent_oid_at(&self, i: usize, slot: usize) -> Result<Oid>;

    /// Author id of row `i` in [`authors`](Self::authors).
    ///
    /// # Errors
    ///
    /// `Internal` when `i` is out of range.
    fn author_at(&self, i: usize) -> Result<u32>;

    /// Author time of row `i` in Unix seconds (clamped to `0 ..= u32::MAX`).
    ///
    /// # Errors
    ///
    /// `Internal` when `i` is out of range.
    fn time_at(&self, i: usize) -> Result<u32>;

    /// Subject of row `i`.
    ///
    /// # Errors
    ///
    /// `Internal` when `i` is out of range.
    fn subject_at(&self, i: usize) -> Result<&str>;

    /// Whether row `i` is a merge commit in git.
    ///
    /// # Errors
    ///
    /// `Internal` when `i` is out of range.
    fn is_merge_at(&self, i: usize) -> Result<bool>;

    /// Bytes held by the columns and the OID indexes. Subject strings and author identities are
    /// not counted.
    fn bytes(&self) -> usize;

    /// The interned authors.
    fn authors(&self) -> &AuthorTable;
}

/// Options of [`CommitGraphStore::new`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommitGraphStoreOptions {
    /// Object format of the repository.
    pub object_format: ObjectFormat,
    /// Rows to allocate up front (for example the initial page size); grows by 1.5x after.
    pub initial_capacity: Option<usize>,
}

impl CommitGraphStoreOptions {
    /// Options for `object_format` with the default capacity.
    pub fn new(object_format: ObjectFormat) -> Self {
        Self {
            object_format,
            initial_capacity: None,
        }
    }
}

/// A row range `[from, to)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RowRange {
    /// First row.
    pub from: usize,
    /// One past the last row.
    pub to: usize,
}

impl RowRange {
    /// The range as a `std` range.
    pub fn as_range(self) -> std::ops::Range<usize> {
        self.from..self.to
    }
}

const DEFAULT_CAPACITY: usize = 1024;
const MERGE_FLAG: u8 = 1;
/// The store never holds more rows than this, so every row number fits in a `u32` column next
/// to the [`NO_ROW`] sentinel.
const MAX_ROWS: usize = (u32::MAX - 1) as usize;

fn clamp_time(t: i64) -> u32 {
    u32::try_from(t.max(0)).unwrap_or(u32::MAX)
}

/// Author ids, `u16` until an id needs more (past 65 536 authors).
#[derive(Debug, Clone)]
enum AuthorIds {
    Narrow(Vec<u16>),
    Wide(Vec<u32>),
}

impl AuthorIds {
    fn get(&self, i: usize) -> u32 {
        match self {
            Self::Narrow(v) => v.get(i).copied().map_or(0, u32::from),
            Self::Wide(v) => v.get(i).copied().unwrap_or(0),
        }
    }

    fn set(&mut self, i: usize, id: u32) {
        if let Self::Narrow(v) = self
            && let Ok(narrow) = u16::try_from(id)
        {
            if let Some(slot) = v.get_mut(i) {
                *slot = narrow;
            }
            return;
        }
        if let Self::Narrow(v) = self {
            *self = Self::Wide(v.iter().copied().map(u32::from).collect());
        }
        if let Self::Wide(v) = self
            && let Some(slot) = v.get_mut(i)
        {
            *slot = id;
        }
    }

    fn resize(&mut self, cap: usize) {
        match self {
            Self::Narrow(v) => v.resize(cap, 0),
            Self::Wide(v) => v.resize(cap, 0),
        }
    }

    fn shift(&mut self, n: usize, k: usize) {
        match self {
            Self::Narrow(v) => v.copy_within(0..n, k),
            Self::Wide(v) => v.copy_within(0..n, k),
        }
    }

    fn bytes(&self) -> usize {
        match self {
            Self::Narrow(v) => v.len() * 2,
            Self::Wide(v) => v.len() * 4,
        }
    }
}

/// The packed OID column as the key source of the store's [`BorrowedOidIndex`].
struct PackedOids<'a> {
    oids: &'a [u8],
    oid_len: usize,
}

impl OidKeySource for PackedOids<'_> {
    fn key_bytes(&self) -> &[u8] {
        self.oids
    }

    fn key_offset(&self, value: u32) -> usize {
        idx(value) * self.oid_len
    }
}

/// Batch positions of commits that are not loaded yet, and their parent count.
struct NewCommits {
    picked: Vec<usize>,
    parents: usize,
}

/// Validates the CSR shape of a batch; a malformed batch is a producer defect.
fn check_batch(batch: &ColumnarBatch, format: ObjectFormat) -> Result<()> {
    let fail = |msg: &str| Err(AppError::internal(format!("ColumnarBatch: {msg}")));
    if batch.object_format != format {
        return fail(&format!(
            "oidLen {} != store {}",
            batch.oid_len(),
            oid_len(format)
        ));
    }
    let len = oid_len(format);
    let count = batch.count;
    if batch.oids.len() < count.saturating_mul(len) {
        return fail("oids too short");
    }
    let offsets = &batch.parent_offsets;
    if !(offsets.len() == count + 1 || (offsets.len() == count && count > 0) || count == 0) {
        return fail("parentOffsets must have count + 1 entries");
    }
    if !batch.parent_oids.len().is_multiple_of(len) {
        return fail("parentOids not a multiple of oidLen");
    }
    let total = batch.parent_oids.len() / len;
    let mut prev = 0usize;
    for &o in offsets {
        let o = idx(o);
        if o < prev || o > total {
            return fail("parentOffsets not monotonic");
        }
        prev = o;
    }
    if batch.author_times.len() < count
        || batch.author_names.len() < count
        || batch.author_emails.len() < count
        || batch.subjects.len() < count
        || batch.is_merge.len() < count
    {
        return fail("a column is shorter than count");
    }
    Ok(())
}

/// Parent entries `[from, to)` of commit `k` of a checked batch.
fn parent_range(batch: &ColumnarBatch, k: usize) -> (usize, usize) {
    let offsets = &batch.parent_offsets;
    let from = offsets.get(k).copied().map_or(0, idx);
    let to = offsets
        .get(k + 1)
        .copied()
        .map_or(batch.parent_oids.len() / batch.oid_len(), idx);
    (from, to.max(from))
}

/// Columnar, append/prepend-only store of the loaded commit graph.
///
/// Per row it keeps the packed OID, a CSR slice of parent rows (`u32`), the author time (`u32`
/// seconds), the interned author id (`u16`, widened to `u32` past 65 536 authors), a flag byte
/// and the subject, plus an open-addressing [`BorrowedOidIndex`] over the OID column. About 37
/// bytes per SHA-1 row plus the index (5-10 bytes), see [`bytes`](GraphStoreView::bytes).
///
/// Parents that are not loaded are [`UNLOADED_ROW`](crate::UNLOADED_ROW) and recorded in a
/// pending side table keyed by OID; a later [`append`](Self::append) or
/// [`prepend`](Self::prepend) that loads them patches every waiting slot.
/// [`pending_parents`](Self::pending_parents) lists them (the frontier of the walk).
///
/// Commits already present are skipped, so overlapping batches are harmless; the returned range
/// covers only the rows actually added.
#[derive(Debug, Clone)]
pub struct CommitGraphStore {
    format: ObjectFormat,
    oid_len: usize,
    authors: AuthorTable,
    length: usize,
    capacity: usize,
    oids: Vec<u8>,
    /// CSR: parents of row i are `parents[parent_start[i] .. parent_start[i + 1]]`.
    parent_start: Vec<u32>,
    parents: Vec<u32>,
    times: Vec<u32>,
    author_ids: AuthorIds,
    flags: Vec<u8>,
    subjects: Vec<Box<str>>,
    index: BorrowedOidIndex,
    /// Pending parents: OID -> group; a group lists the parent slots waiting for that OID.
    pending_index: OidIndex,
    pending_groups: Vec<Option<Vec<u32>>>,
    pending_oids: Vec<Oid>,
    pending_live: usize,
    /// Parent slot position -> pending group.
    slot_group: HashMap<u32, u32>,
}

impl CommitGraphStore {
    /// An empty store.
    pub fn new(opts: CommitGraphStoreOptions) -> Self {
        let capacity = opts.initial_capacity.unwrap_or(DEFAULT_CAPACITY).max(1);
        let len = oid_len(opts.object_format);
        // Average parents per row assumed when sizing the parents column: 1.125.
        let parents = (capacity * 9).div_ceil(8);
        Self {
            format: opts.object_format,
            oid_len: len,
            authors: AuthorTable::new(),
            length: 0,
            capacity,
            oids: vec![0; capacity * len],
            parent_start: vec![0; capacity + 1],
            parents: vec![0; parents],
            times: vec![0; capacity],
            author_ids: AuthorIds::Narrow(vec![0; capacity]),
            flags: vec![0; capacity],
            subjects: Vec::new(),
            index: BorrowedOidIndex::new(opts.object_format, capacity),
            pending_index: OidIndex::new(opts.object_format, 0),
            pending_groups: Vec::new(),
            pending_oids: Vec::new(),
            pending_live: 0,
            slot_group: HashMap::new(),
        }
    }

    /// The packed OID bytes of row `i`.
    ///
    /// # Errors
    ///
    /// `Internal` when `i` is out of range.
    pub fn oid_bytes_at(&self, i: usize) -> Result<&[u8]> {
        self.check_row(i)?;
        self.oids
            .get(i * self.oid_len..(i + 1) * self.oid_len)
            .ok_or_else(|| out_of_range(i))
    }

    /// Distinct OIDs that loaded rows name as parents but that are not loaded themselves.
    pub fn pending_parents(&self) -> Vec<Oid> {
        self.pending_groups
            .iter()
            .zip(&self.pending_oids)
            .filter(|(g, _)| g.is_some())
            .map(|(_, oid)| oid.clone())
            .collect()
    }

    /// Appends the batch's new commits after the existing rows (the next page of the walk).
    ///
    /// Returns the rows added, `[from, to)`; `from == to` when every commit was already loaded.
    ///
    /// # Errors
    ///
    /// `Internal` (a producer defect) when the batch is malformed or of another object format,
    /// or when the store would exceed `u32::MAX - 1` rows; the store is unchanged then.
    pub fn append(&mut self, batch: &ColumnarBatch) -> Result<RowRange> {
        check_batch(batch, self.format)?;
        let take = self.new_commits(batch)?;
        let from = self.length;
        self.ensure_capacity(from + take.picked.len(), take.parents)?;
        self.subjects
            .resize(from + take.picked.len(), Box::default());
        let mut pos = self.parent_start.get(from).copied().map_or(0, idx);
        for (row, &k) in (from..).zip(&take.picked) {
            self.write_row(row, batch, k)?;
            self.index_row(row)?;
        }
        let mut row = from;
        for &k in &take.picked {
            pos = self.link_parents(row, pos, batch, k)?;
            row += 1;
        }
        self.length = row;
        self.resolve_pending(from, row);
        Ok(RowRange { from, to: row })
    }

    /// Inserts the batch's new commits before the existing rows (new commits on top after a
    /// refresh, such as `log <newTips> ^<oldTips>`). Every existing row number moves down by the
    /// number of rows added, so layouts over this store start over (they detect it).
    ///
    /// Returns the rows added, `[0, to)`.
    ///
    /// # Errors
    ///
    /// `Internal` (a producer defect) when the batch is malformed or of another object format,
    /// or when the store would exceed `u32::MAX - 1` rows; the store is unchanged then.
    pub fn prepend(&mut self, batch: &ColumnarBatch) -> Result<RowRange> {
        check_batch(batch, self.format)?;
        let take = self.new_commits(batch)?;
        let k = take.picked.len();
        if k == 0 {
            return Ok(RowRange { from: 0, to: 0 });
        }
        let n = self.length;
        let len = self.oid_len;
        let old_parents = self.parent_start.get(n).copied().map_or(0, idx);
        self.ensure_capacity(n + k, take.parents)?;
        let p = take.parents;
        let (k32, p32) = (row32(k), row32(p));
        // Shift every column down by k rows (and the parents column by p slots).
        self.oids.copy_within(0..n * len, k * len);
        self.times.copy_within(0..n, k);
        self.author_ids.shift(n, k);
        self.flags.copy_within(0..n, k);
        self.parents.copy_within(0..old_parents, p);
        for v in self.parents.iter_mut().skip(p).take(old_parents) {
            if *v != NO_ROW {
                *v += k32;
            }
        }
        for i in (0..=n).rev() {
            let v = self.parent_start.get(i).copied().unwrap_or(0);
            if let Some(slot) = self.parent_start.get_mut(i + k) {
                *slot = v + p32;
            }
        }
        let old = std::mem::take(&mut self.subjects);
        self.subjects = Vec::with_capacity(n + k);
        self.subjects.resize(k, Box::default());
        self.subjects.extend(old);
        self.index.offset_values(k32);
        self.shift_pending_slots(p32);
        self.length = n + k;
        for (row, &c) in take.picked.iter().enumerate() {
            self.write_row(row, batch, c)?;
            self.index_row(row)?;
        }
        let mut pos = 0;
        for (row, &c) in take.picked.iter().enumerate() {
            pos = self.link_parents(row, pos, batch, c)?;
        }
        self.resolve_pending(0, k);
        Ok(RowRange { from: 0, to: k })
    }

    fn check_row(&self, i: usize) -> Result<()> {
        if i < self.length {
            Ok(())
        } else {
            Err(out_of_range(i))
        }
    }

    fn keys(&self) -> PackedOids<'_> {
        PackedOids {
            oids: &self.oids,
            oid_len: self.oid_len,
        }
    }

    fn find_row(&self, bytes: &[u8], offset: usize) -> Option<u32> {
        self.index.find(&self.keys(), bytes, offset)
    }

    fn index_row(&mut self, row: usize) -> Result<()> {
        let keys = PackedOids {
            oids: &self.oids,
            oid_len: self.oid_len,
        };
        self.index
            .insert(&keys, &self.oids, row * self.oid_len, row32(row))
    }

    /// Batch positions of commits that are not loaded yet (first occurrence only).
    fn new_commits(&self, batch: &ColumnarBatch) -> Result<NewCommits> {
        let mut picked = Vec::new();
        let mut parents = 0;
        let mut seen = OidIndex::new(self.format, batch.count);
        for k in 0..batch.count {
            let at = k * self.oid_len;
            if self.find_row(&batch.oids, at).is_some() || seen.find(&batch.oids, at).is_some() {
                continue;
            }
            seen.insert(&batch.oids, at, row32(k))?;
            picked.push(k);
            let (from, to) = parent_range(batch, k);
            parents += to - from;
        }
        Ok(NewCommits { picked, parents })
    }

    fn write_row(&mut self, row: usize, batch: &ColumnarBatch, k: usize) -> Result<()> {
        let len = self.oid_len;
        if let (Some(dst), Some(src)) = (
            self.oids.get_mut(row * len..(row + 1) * len),
            batch.oids.get(k * len..(k + 1) * len),
        ) {
            dst.copy_from_slice(src);
        }
        if let Some(t) = self.times.get_mut(row) {
            *t = clamp_time(batch.author_times.get(k).copied().unwrap_or(0));
        }
        let name = batch.author_names.get(k).map_or("", String::as_str);
        let email = batch.author_emails.get(k).map_or("", String::as_str);
        let author = self.authors.intern(name, email)?;
        self.author_ids.set(row, author);
        if let Some(f) = self.flags.get_mut(row) {
            *f = if batch.is_merge.get(k).copied().unwrap_or(false) {
                MERGE_FLAG
            } else {
                0
            };
        }
        if let Some(s) = self.subjects.get_mut(row) {
            *s = batch.subjects.get(k).map_or("", String::as_str).into();
        }
        Ok(())
    }

    /// Writes the parent slots of `row` starting at `pos`; returns the next free slot.
    fn link_parents(
        &mut self,
        row: usize,
        mut pos: usize,
        batch: &ColumnarBatch,
        k: usize,
    ) -> Result<usize> {
        let len = self.oid_len;
        let (from, to) = parent_range(batch, k);
        if let Some(s) = self.parent_start.get_mut(row) {
            *s = row32(pos);
        }
        for j in from..to {
            let at = j * len;
            let value = if let Some(parent) = self.find_row(&batch.parent_oids, at) {
                parent
            } else {
                self.add_pending(&batch.parent_oids, at, row32(pos))?;
                NO_ROW
            };
            if let Some(slot) = self.parents.get_mut(pos) {
                *slot = value;
            }
            pos += 1;
        }
        if let Some(s) = self.parent_start.get_mut(row + 1) {
            *s = row32(pos);
        }
        Ok(pos)
    }

    fn add_pending(&mut self, bytes: &[u8], at: usize, slot: u32) -> Result<()> {
        let known = self
            .pending_index
            .find(bytes, at)
            .filter(|&g| self.pending_groups.get(idx(g)).is_some_and(Option::is_some));
        let group = if let Some(g) = known {
            g
        } else {
            let g = row32(self.pending_groups.len());
            let oid = Oid::from_bytes(bytes.get(at..at + self.oid_len).unwrap_or_default())?;
            self.pending_groups.push(Some(Vec::new()));
            self.pending_oids.push(oid);
            self.pending_index.insert(bytes, at, g)?;
            self.pending_live += 1;
            g
        };
        if let Some(Some(slots)) = self.pending_groups.get_mut(idx(group)) {
            slots.push(slot);
        }
        self.slot_group.insert(slot, group);
        Ok(())
    }

    /// Patches pending slots waiting for any of the rows `[from, to)`.
    fn resolve_pending(&mut self, from: usize, to: usize) {
        if self.pending_live == 0 {
            return;
        }
        for row in from..to {
            let Some(group) = self.pending_index.find(&self.oids, row * self.oid_len) else {
                continue;
            };
            let Some(slots) = self
                .pending_groups
                .get_mut(idx(group))
                .and_then(Option::take)
            else {
                continue;
            };
            for slot in slots {
                if let Some(p) = self.parents.get_mut(idx(slot)) {
                    *p = row32(row);
                }
                self.slot_group.remove(&slot);
            }
            self.pending_live -= 1;
        }
        self.compact_pending();
    }

    /// Rebuilds the pending side table once most of its groups are resolved.
    fn compact_pending(&mut self) {
        let total = self.pending_groups.len();
        if total < 64 || self.pending_live * 2 > total {
            return;
        }
        let mut groups = Vec::with_capacity(self.pending_live);
        let mut oids = Vec::with_capacity(self.pending_live);
        let mut index = OidIndex::new(self.format, self.pending_live);
        let mut slot_group = HashMap::new();
        let old_groups = std::mem::take(&mut self.pending_groups);
        let old_oids = std::mem::take(&mut self.pending_oids);
        for (slots, oid) in old_groups.into_iter().zip(old_oids) {
            let Some(slots) = slots else { continue };
            let id = row32(groups.len());
            // Bytes of a valid Oid always form an in-bounds key.
            let _ = index.insert(&oid.to_bytes(), 0, id);
            for &s in &slots {
                slot_group.insert(s, id);
            }
            groups.push(Some(slots));
            oids.push(oid);
        }
        self.pending_groups = groups;
        self.pending_oids = oids;
        self.pending_index = index;
        self.slot_group = slot_group;
    }

    fn shift_pending_slots(&mut self, delta: u32) {
        if delta == 0 || self.slot_group.is_empty() {
            return;
        }
        self.slot_group = self
            .slot_group
            .drain()
            .map(|(slot, group)| (slot + delta, group))
            .collect();
        for slots in self.pending_groups.iter_mut().flatten() {
            for s in slots {
                *s += delta;
            }
        }
    }

    /// Makes room for `rows` rows and `extra_parents` more parent slots.
    fn ensure_capacity(&mut self, rows: usize, extra_parents: usize) -> Result<()> {
        let used = self.parent_start.get(self.length).copied().map_or(0, idx);
        let needed = used + extra_parents;
        if rows > MAX_ROWS || needed > MAX_ROWS {
            return Err(AppError::internal(
                "CommitGraphStore: more than u32::MAX - 1 rows or parents",
            ));
        }
        if rows > self.capacity {
            let cap = rows.max((self.capacity * 3).div_ceil(2));
            self.oids.resize(cap * self.oid_len, 0);
            self.parent_start.resize(cap + 1, 0);
            self.times.resize(cap, 0);
            self.author_ids.resize(cap);
            self.flags.resize(cap, 0);
            self.capacity = cap;
        }
        if needed > self.parents.len() {
            let cap = needed.max((self.parents.len() * 3).div_ceil(2));
            self.parents.resize(cap, 0);
        }
        Ok(())
    }
}

fn out_of_range(i: usize) -> AppError {
    AppError::internal(format!("graph row {i} out of range"))
}

impl GraphStoreView for CommitGraphStore {
    fn len(&self) -> usize {
        self.length
    }

    fn object_format(&self) -> ObjectFormat {
        self.format
    }

    fn index_of(&self, oid: &Oid) -> Option<usize> {
        if oid.format() != self.format {
            return None;
        }
        self.index_of_bytes(&oid.to_bytes())
    }

    fn index_of_bytes(&self, oid: &[u8]) -> Option<usize> {
        if oid.len() != self.oid_len {
            return None;
        }
        self.find_row(oid, 0).map(idx)
    }

    fn oid_at(&self, i: usize) -> Result<Oid> {
        Oid::from_bytes(self.oid_bytes_at(i)?)
    }

    fn parents_of(&self, i: usize) -> Result<&[u32]> {
        self.check_row(i)?;
        let from = self.parent_start.get(i).copied().map_or(0, idx);
        let to = self.parent_start.get(i + 1).copied().map_or(0, idx);
        self.parents.get(from..to).ok_or_else(|| out_of_range(i))
    }

    fn parent_oid_at(&self, i: usize, slot: usize) -> Result<Oid> {
        self.check_row(i)?;
        let start = self.parent_start.get(i).copied().map_or(0, idx);
        let end = self.parent_start.get(i + 1).copied().map_or(0, idx);
        let pos = start + slot;
        if pos >= end {
            return Err(AppError::internal(format!(
                "CommitGraphStore: row {i} has no parent slot {slot}"
            )));
        }
        let row = self.parents.get(pos).copied().unwrap_or(NO_ROW);
        if row != NO_ROW {
            return self.oid_at(idx(row));
        }
        self.slot_group
            .get(&row32(pos))
            .and_then(|&g| self.pending_oids.get(idx(g)))
            .cloned()
            .ok_or_else(|| AppError::internal("CommitGraphStore: pending slot without an OID"))
    }

    fn author_at(&self, i: usize) -> Result<u32> {
        self.check_row(i)?;
        Ok(self.author_ids.get(i))
    }

    fn time_at(&self, i: usize) -> Result<u32> {
        self.check_row(i)?;
        Ok(self.times.get(i).copied().unwrap_or(0))
    }

    fn subject_at(&self, i: usize) -> Result<&str> {
        self.check_row(i)?;
        Ok(self.subjects.get(i).map_or("", |s| s))
    }

    fn is_merge_at(&self, i: usize) -> Result<bool> {
        self.check_row(i)?;
        Ok(self.flags.get(i).is_some_and(|f| f & MERGE_FLAG != 0))
    }

    fn bytes(&self) -> usize {
        self.oids.len()
            + self.parent_start.len() * 4
            + self.parents.len() * 4
            + self.times.len() * 4
            + self.author_ids.bytes()
            + self.flags.len()
            + self.index.bytes()
            + self.pending_index.bytes()
    }

    fn authors(&self) -> &AuthorTable {
        &self.authors
    }
}

#[cfg(test)]
#[path = "commit_graph_store_tests.rs"]
mod tests;
