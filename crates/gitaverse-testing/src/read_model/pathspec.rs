//! Pathspec matching for the in-memory read model: the [`Pathspec`] subset of gitglossary(7)
//! (port of `read-model/pathspec.ts`).

use gitaverse_ports::{Pathspec, PathspecMagic};
use regex::Regex;

fn glob_to_regex(glob: &str, icase: bool) -> Option<Regex> {
    let chars: Vec<char> = glob.chars().collect();
    let mut re = String::from(if icase { "(?i)^" } else { "^" });
    let mut i = 0;
    while i < chars.len() {
        match chars[i] {
            '*' if chars.get(i + 1) == Some(&'*') => {
                re.push_str(".*");
                i += 1;
                if chars.get(i + 1) == Some(&'/') {
                    i += 1;
                }
            }
            '*' => re.push_str("[^/]*"),
            '?' => re.push_str("[^/]"),
            c => re.push_str(&regex::escape(&c.to_string())),
        }
        i += 1;
    }
    re.push_str("(/.*)?$");
    Regex::new(&re).ok()
}

fn matches_one(spec: &Pathspec, path: &str) -> bool {
    let icase = spec.magic == Some(PathspecMagic::Icase);
    let p = if icase {
        path.to_lowercase()
    } else {
        path.to_owned()
    };
    let s = if icase {
        spec.path.to_lowercase()
    } else {
        spec.path.clone()
    };
    let s = s.trim_end_matches('/');
    if s == "." || s.is_empty() {
        return true;
    }
    if spec.magic == Some(PathspecMagic::Glob) {
        return glob_to_regex(s, false).is_some_and(|re| re.is_match(&p));
    }
    p == s || p.starts_with(&format!("{s}/"))
}

/// A predicate over repository-relative paths: true when any non-exclude spec matches and no
/// `exclude` spec does. No specs (or only excludes) select every path not excluded. Without
/// magic a spec is literal: it selects the path itself and everything below it.
pub(crate) fn pathspec_matcher(specs: &[Pathspec]) -> impl Fn(&str) -> bool + use<> {
    let include: Vec<Pathspec> = specs
        .iter()
        .filter(|s| s.magic != Some(PathspecMagic::Exclude))
        .cloned()
        .collect();
    let exclude: Vec<Pathspec> = specs
        .iter()
        .filter(|s| s.magic == Some(PathspecMagic::Exclude))
        .map(|s| Pathspec::new(s.path.clone()))
        .collect();
    move |path: &str| {
        (include.is_empty() || include.iter().any(|s| matches_one(s, path)))
            && !exclude.iter().any(|s| matches_one(s, path))
    }
}
