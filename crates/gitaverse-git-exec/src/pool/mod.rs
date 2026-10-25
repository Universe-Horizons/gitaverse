//! The `cat-file --batch-command` process pool.

mod byte_reader;
mod cat_file_pool;

#[cfg(test)]
mod tests;

pub use cat_file_pool::{
    CatFileBatchPool, CatFileBatchPoolOptions, CatFilePoolStats, ObjectContent, ObjectInfo,
    ObjectReadOptions,
};
