//! Object parsers: `cat-file --batch`, `ls-files` and `ls-tree`. Port of `src/objects`.

mod cat_file_batch_parser;
mod ls_files_parser;
mod ls_tree_parser;

pub use cat_file_batch_parser::{
    CatFileBatchParser, CatFileBatchParserOptions, CatFileRecord, ObjectType,
};
pub use ls_files_parser::{LsFilesEntry, LsFilesParser, LsFilesParserOptions};
pub use ls_tree_parser::LsTreeParser;
