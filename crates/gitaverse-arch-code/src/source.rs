//! Source files, prepared once for every detector of source text: the language, the text without
//! its Rust test items, the masked forms and the line numbers. Files that are test code (a module
//! declared under `#[cfg(test)]` without a body) are left out.

use std::collections::BTreeSet;

use gitaverse_arch_model::{FileRole, SourceFile};

use crate::lex::{Lang, Lexed, lex};
use crate::testcode::{module_files, strip_test_items};
use crate::text::Lines;

/// A source file ready for the detectors.
#[derive(Debug, Clone)]
pub(crate) struct Source<'a> {
    /// The repository-relative path.
    pub(crate) path: &'a str,
    /// Its language.
    pub(crate) lang: Lang,
    /// The masked text.
    pub(crate) lexed: Lexed,
    /// Its line starts.
    pub(crate) lines: Lines,
}

/// The language of a source path, by extension.
pub(crate) fn lang_of(path: &str) -> Option<Lang> {
    let ext = path.rsplit_once('.').map(|(_, e)| e)?;
    match ext {
        "ts" | "tsx" | "mts" | "cts" | "js" | "jsx" | "mjs" | "cjs" => Some(Lang::Js),
        "rs" => Some(Lang::Rust),
        "py" => Some(Lang::Python),
        "go" => Some(Lang::Go),
        "java" => Some(Lang::Java),
        "kt" | "kts" => Some(Lang::Kotlin),
        "cs" => Some(Lang::CSharp),
        _ => None,
    }
}

/// The source files of `files` (role `Source`, a known language), prepared, in path order;
/// Rust test items are blanked and the files of test modules are left out.
pub(crate) fn prepare(files: &[SourceFile]) -> Vec<Source<'_>> {
    let mut texts: Vec<(&SourceFile, Lang, String)> = Vec::new();
    let mut test_files: BTreeSet<String> = BTreeSet::new();
    let mut test_dirs: BTreeSet<String> = BTreeSet::new();
    for f in files.iter().filter(|f| f.role == FileRole::Source) {
        let Some(lang) = lang_of(&f.path) else {
            continue;
        };
        let text = if lang == Lang::Rust {
            let stripped = strip_test_items(&f.text);
            for m in &stripped.test_modules {
                let (file, dir) = module_files(&f.path, m);
                test_files.insert(file);
                test_dirs.insert(dir);
            }
            stripped.text
        } else {
            f.text.to_string()
        };
        texts.push((f, lang, text));
    }
    let mut out: Vec<Source<'_>> = texts
        .into_iter()
        .filter(|(f, _, _)| {
            !test_files.contains(f.path.as_ref())
                && !test_dirs.iter().any(|d| f.path.starts_with(d.as_str()))
        })
        .map(|(f, lang, text)| Source {
            path: &f.path,
            lang,
            lines: Lines::new(&text),
            lexed: lex(&text, lang),
        })
        .collect();
    out.sort_by(|a, b| a.path.cmp(b.path));
    out.dedup_by(|a, b| a.path == b.path);
    out
}
