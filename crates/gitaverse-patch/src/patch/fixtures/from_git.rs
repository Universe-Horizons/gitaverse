//! Test-only conversion of `git diff` output into `FileDiff` records (port of
//! `__fixtures__/from-git.ts`): a minimal stand-in for the unified diff parser of
//! `gitaverse-git-parsers`, sharing this crate's section splitter. It follows the contract the
//! patch algebra relies on: `DiffLine.text` excludes the LF but keeps the CR of a CRLF line;
//! `\ No newline at end of file` sets `no_newline` on its line.

use gitaverse_domain::{
    DiffLine, DiffLineKind, DiffStatus, FileDiff, FileDiffSummary, FileEol, Hunk, HunkHeader,
    NoNewlineAtEof, RepoRelativePath,
};

use crate::{RawFileSection, RawHunk, parse_patch};

/// Undoes git's C quoting (octal escapes are UTF-8 bytes). Unquoted names pass through.
pub(crate) fn unquote(token: &str) -> String {
    let Some(inner) = token
        .strip_prefix('"')
        .map(|t| t.strip_suffix('"').unwrap_or(t))
    else {
        return token.to_owned();
    };
    let mut bytes: Vec<u8> = Vec::new();
    let mut chars = inner.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\\' {
            let mut buf = [0_u8; 4];
            bytes.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
            continue;
        }
        let Some(next) = chars.next() else {
            break;
        };
        if next.is_digit(8) {
            let mut code = next.to_digit(8).unwrap();
            for _ in 0..2 {
                if let Some(d) = chars.peek().and_then(|c| c.to_digit(8)) {
                    code = code * 8 + d;
                    chars.next();
                } else {
                    break;
                }
            }
            bytes.push(u8::try_from(code & 0xff).unwrap());
            continue;
        }
        let byte = match next {
            'a' => 7,
            'b' => 8,
            't' => 9,
            'n' => 10,
            'v' => 11,
            'f' => 12,
            'r' => 13,
            other => u8::try_from(u32::from(other) & 0xff).unwrap(),
        };
        bytes.push(byte);
    }
    String::from_utf8(bytes).expect("a quoted name is UTF-8")
}

fn name_of(raw: &str) -> Option<String> {
    let token = raw.strip_suffix('\t').unwrap_or(raw);
    if token == "/dev/null" {
        return None;
    }
    let name = unquote(token);
    Some(
        name.strip_prefix("a/")
            .or_else(|| name.strip_prefix("b/"))
            .unwrap_or(&name)
            .to_owned(),
    )
}

fn value<'a>(header: &'a [String], prefix: &str) -> Option<&'a str> {
    header.iter().find_map(|l| l.strip_prefix(prefix))
}

fn hunk_of(raw: &RawHunk) -> Hunk {
    let start = |range: &str| -> u32 { range.split(',').next().unwrap().parse().unwrap() };
    let os = start(&raw.old_range);
    let ns = start(&raw.new_range);
    let mut o = if raw.old_count == 0 { os } else { os - 1 };
    let mut n = if raw.new_count == 0 { ns } else { ns - 1 };
    let mut lines: Vec<DiffLine> = Vec::new();
    for line in &raw.body {
        let text = line.get(1..).unwrap_or_default();
        match line.chars().next() {
            Some('\\') => {
                if let Some(prev) = lines.last_mut() {
                    prev.no_newline = Some(true);
                }
            }
            Some('-') => {
                o += 1;
                let mut l = DiffLine::new(DiffLineKind::Del, text);
                l.old_no = Some(o);
                lines.push(l);
            }
            Some('+') => {
                n += 1;
                let mut l = DiffLine::new(DiffLineKind::Add, text);
                l.new_no = Some(n);
                lines.push(l);
            }
            _ => {
                o += 1;
                n += 1;
                let mut l = DiffLine::new(DiffLineKind::Context, text);
                l.old_no = Some(o);
                l.new_no = Some(n);
                lines.push(l);
            }
        }
    }
    let section = raw.rest.strip_prefix(' ').unwrap_or(&raw.rest);
    Hunk {
        header: HunkHeader {
            old_start: os,
            old_lines: u32::try_from(raw.old_count).unwrap(),
            new_start: ns,
            new_lines: u32::try_from(raw.new_count).unwrap(),
            section: (!section.is_empty()).then(|| section.to_owned()),
        },
        lines,
    }
}

/// The mode of `index <a>..<b> <mode>` (TS `/^index \S+ (\d+)$/`).
fn index_mode(header: &[String]) -> Option<String> {
    let line = header.iter().find(|l| l.starts_with("index "))?;
    let rest = line.strip_prefix("index ")?;
    let (token, mode) = rest.split_once(' ')?;
    let valid = !token.is_empty()
        && !token.contains(char::is_whitespace)
        && !mode.is_empty()
        && mode.bytes().all(|b| b.is_ascii_digit());
    valid.then(|| mode.to_owned())
}

fn section_to_file_diff(s: &RawFileSection) -> FileDiff {
    let h = &s.header;
    let rename_from = value(h, "rename from ");
    let rename_to = value(h, "rename to ");
    let copy_from = value(h, "copy from ");
    let copy_to = value(h, "copy to ");
    let minus = value(h, "--- ");
    let plus = value(h, "+++ ");
    let status = if value(h, "new file mode ").is_some() {
        DiffStatus::Added
    } else if value(h, "deleted file mode ").is_some() {
        DiffStatus::Deleted
    } else if rename_from.is_some() {
        DiffStatus::Renamed
    } else if copy_from.is_some() {
        DiffStatus::Copied
    } else {
        DiffStatus::Modified
    };
    let mut orig: Option<String> = None;
    let path: Option<String> = if rename_to.is_some() || copy_to.is_some() {
        orig = Some(unquote(rename_from.or(copy_from).unwrap_or_default()));
        Some(unquote(rename_to.or(copy_to).unwrap_or_default()))
    } else if plus.is_some() || minus.is_some() {
        name_of(plus.unwrap_or_default()).or_else(|| name_of(minus.unwrap_or_default()))
    } else {
        // `diff --git a/X b/X` without ---/+++ (mode change only): the two names are equal.
        let rest = h[0].strip_prefix("diff --git ").unwrap();
        if rest.starts_with('"') {
            let end = rest.find("\" ").unwrap();
            name_of(&rest[..=end])
        } else {
            Some(rest[2..=(rest.len() - 3) / 2].to_owned())
        }
    };
    let hunks: Vec<Hunk> = s.hunks.iter().map(hunk_of).collect();
    let all: Vec<&DiffLine> = hunks.iter().flat_map(|x| &x.lines).collect();
    let cr = all.iter().filter(|l| l.text.ends_with('\r')).count();
    let count_kind =
        |k: DiffLineKind| u32::try_from(all.iter().filter(|l| l.kind == k).count()).unwrap();
    let similarity = value(h, "similarity index ").map(|v| {
        let digits: String = v.chars().take_while(char::is_ascii_digit).collect();
        digits.parse::<u8>().unwrap()
    });
    let index_mode = index_mode(h);
    let mode_old = value(h, "old mode ")
        .or_else(|| value(h, "deleted file mode "))
        .map(str::to_owned)
        .or_else(|| index_mode.clone());
    let mode_new = value(h, "new mode ")
        .or_else(|| value(h, "new file mode "))
        .map(str::to_owned)
        .or(index_mode);
    FileDiff {
        summary: FileDiffSummary {
            path: RepoRelativePath::parse(&path.unwrap_or_default()).unwrap(),
            orig_path: orig.map(|o| RepoRelativePath::parse(&o).unwrap()),
            status,
            similarity,
            additions: Some(count_kind(DiffLineKind::Add)),
            deletions: Some(count_kind(DiffLineKind::Del)),
            binary: s.binary,
            mode_old,
            mode_new,
            submodule: None,
        },
        eol: if cr == 0 {
            FileEol::Lf
        } else if cr == all.len() {
            FileEol::Crlf
        } else {
            FileEol::Mixed
        },
        no_newline_at_eof: NoNewlineAtEof {
            old: all
                .iter()
                .any(|l| l.kind != DiffLineKind::Add && l.no_newline == Some(true)),
            new: all
                .iter()
                .any(|l| l.kind != DiffLineKind::Del && l.no_newline == Some(true)),
        },
        hunks,
        truncated: false,
    }
}

/// Every file of `git diff` output, as `FileDiff`s. Panics on malformed input.
pub(crate) fn file_diffs_from_git(text: &str) -> Vec<FileDiff> {
    let parsed = parse_patch(text)
        .unwrap_or_else(|e| panic!("git produced an unparsable diff: {}", e.code()));
    parsed.files.iter().map(section_to_file_diff).collect()
}

/// The single file diff of a `git diff` text.
pub(crate) fn fd(text: &str) -> FileDiff {
    file_diffs_from_git(text)
        .into_iter()
        .next()
        .expect("no file in diff")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unquotes_c_quoted_names() {
        assert_eq!(unquote("plain"), "plain");
        assert_eq!(unquote("\"a\\tb\""), "a\tb");
        assert_eq!(unquote("\"\\303\\274\""), "ü");
        assert_eq!(unquote("\"q\\\"u\\\\\""), "q\"u\\");
    }
}
