//! Storage.

/// Options of a load.
pub struct Options {
    /// Skip the cache.
    pub fresh: bool,
    /// The most records to read.
    pub limit: usize,
}

/// A store of records.
pub trait Store {
    /// Loads a record, with options.
    fn load(&self, id: u64, opts: &Options) -> Option<String>;

    /// Saves a record.
    fn save(&mut self, id: u32, value: String);
}

/// The number of records a store keeps.
pub const CAPACITY: usize = 64;
