//! Storage.

/// Options of a load.
pub struct Options {
    /// Skip the cache.
    pub fresh: bool,
}

/// A store of records.
pub trait Store {
    /// Loads a record.
    fn load(&self, id: u32) -> Option<String>;

    /// Saves a record.
    fn save(&mut self, id: u32, value: String);
}

/// The number of records a store keeps.
pub const CAPACITY: usize = 64;
