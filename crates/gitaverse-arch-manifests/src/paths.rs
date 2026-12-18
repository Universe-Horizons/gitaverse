//! Repository-relative paths: directories, file names, joins and workspace globs.

/// The directory of a repository-relative path: `""` for a file at the root.
pub(crate) fn dir_of(path: &str) -> &str {
    path.rfind('/').map_or("", |i| path.get(..i).unwrap_or(""))
}

/// The last segment of a path.
pub(crate) fn file_name(path: &str) -> &str {
    path.rfind('/')
        .map_or(path, |i| path.get(i + 1..).unwrap_or(""))
}

/// `dir/rel` as a normalised repository-relative path (`.` and `..` resolved, `\` read as `/`,
/// no trailing slash): `None` for an absolute path or one that leaves the repository.
pub(crate) fn join(dir: &str, rel: &str) -> Option<String> {
    let rel = rel.trim();
    if rel.starts_with('/') || rel.starts_with('\\') || rel.contains(':') {
        return None;
    }
    let mut parts: Vec<&str> = dir.split('/').filter(|s| !s.is_empty()).collect();
    for segment in rel.split(['/', '\\']) {
        match segment {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            other => parts.push(other),
        }
    }
    Some(parts.join("/"))
}

/// The path of `path` relative to `base` when it lies under it (`""` for `base` itself).
pub(crate) fn relative_to<'a>(path: &'a str, base: &str) -> Option<&'a str> {
    if base.is_empty() {
        return Some(path);
    }
    if path == base {
        return Some("");
    }
    path.strip_prefix(base)?.strip_prefix('/')
}

/// Whether `path` matches the workspace glob `pattern`, segment by segment: `*` and `?` within a
/// segment, `**` for any number of segments. A leading `./` and a trailing `/` are ignored.
pub(crate) fn glob_match(pattern: &str, path: &str) -> bool {
    let pattern = pattern
        .trim()
        .trim_start_matches("./")
        .trim_end_matches('/');
    let pattern: Vec<&str> = pattern
        .split('/')
        .filter(|s| !s.is_empty() && *s != ".")
        .collect();
    let path: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    segments_match(&pattern, &path)
}

fn segments_match(pattern: &[&str], path: &[&str]) -> bool {
    // Iterative with one backtrack point per `**`, so no input makes it exponential.
    let (mut p, mut s) = (0usize, 0usize);
    let mut star: Option<(usize, usize)> = None;
    loop {
        match pattern.get(p) {
            Some(&"**") => {
                star = Some((p, s));
                p += 1;
                continue;
            }
            Some(seg) => {
                if let Some(part) = path.get(s)
                    && segment_match(seg, part)
                {
                    p += 1;
                    s += 1;
                    continue;
                }
            }
            None => {
                if s == path.len() {
                    return true;
                }
            }
        }
        match star {
            Some((sp, ss)) if ss < path.len() => {
                star = Some((sp, ss + 1));
                p = sp + 1;
                s = ss + 1;
            }
            _ => return false,
        }
    }
}

/// `*` (any characters) and `?` (one character) within one segment.
fn segment_match(pattern: &str, text: &str) -> bool {
    let pattern: Vec<char> = pattern.chars().collect();
    let text: Vec<char> = text.chars().collect();
    let (mut p, mut t) = (0usize, 0usize);
    let mut star: Option<(usize, usize)> = None;
    while t < text.len() {
        match pattern.get(p) {
            Some('*') => {
                star = Some((p, t));
                p += 1;
            }
            Some(c) if *c == '?' || Some(c) == text.get(t) => {
                p += 1;
                t += 1;
            }
            _ => match star {
                Some((sp, st)) => {
                    star = Some((sp, st + 1));
                    p = sp + 1;
                    t = st + 1;
                }
                None => return false,
            },
        }
    }
    pattern
        .get(p..)
        .is_some_and(|rest| rest.iter().all(|c| *c == '*'))
}

#[cfg(test)]
#[path = "paths_tests.rs"]
mod tests;
