//! What the code talks to: catalogue products found through manifest dependencies, SDK imports,
//! URL hosts in string literals, string literals that are a catalogue host on their own,
//! connection-string schemes, programs run as commands and programs named by their executable's
//! file name; and unknown HTTP APIs by their host.
//!
//! A string literal whose whole content is a host name (`"gitlab.com"`, `"gitlab.com:443"`)
//! counts as a URL with that host when the catalogue knows the host and the literal stands where
//! the code keeps or tests a host (module `place`): compared with a value, or the value of a
//! name, a function or an argument that says it holds a host or an address
//! (`default_hosts: vec!["gitlab.com".to_owned()]`, `h == "gitlab.com"`). Code that keeps a host
//! apart from its URLs builds them from it. User-facing text names hosts too (a clone dialog's
//! hint `("GitLab", "gitlab.com")`, a label, a placeholder), and is never a use. A bare host the
//! catalogue does not know gives nothing, since no guess is made from a bare word; nor does a
//! literal with anything beside the host (a path, a space, an at sign, a placeholder).
//!
//! A program is found two ways. `Command::new("git")` in Rust, or `spawn('kubectl', …)` in a
//! JavaScript file that imports a process module, runs it (`runs git`). And a string literal
//! whose last part, after the last slash or backslash, is `<name>.exe` in any letter case, where
//! `<name>` is a program of the catalogue, names its executable (`names git.exe`): nobody writes
//! `git.exe` except to find or start git, even when the program is started later through a
//! resolved path. Both are approximate (`Heuristic`); the bare word `git`, `legit.exe` or
//! `git.exec` is no use.
//!
//! `matched` is built from names only: a package name, a host, `scheme <name>://`, a program.
//! Never a whole URL, which may carry credentials or a value.

use std::sync::{Arc, OnceLock};

use gitaverse_arch_model::{
    Confidence, DepKind, Evidence, ExternalCategory, LineSpan, PackageFact, RelationKind, UseFact,
    UseVia,
};
use regex::Regex;

use crate::catalogue::{Catalogue, Record};
use crate::lex::Lang;
use crate::source::Source;
use crate::text::{evidence, is_ident_byte};

mod place;

/// A use of the catalogue product `p`.
pub(crate) fn use_fact(p: &Record, via: UseVia, evidence: Evidence) -> UseFact {
    UseFact {
        product: Some(p.id.clone()),
        host: None,
        name: p.name.clone(),
        category: p.category,
        via,
        relation: p.relation,
        label: p.label.clone(),
        evidence,
    }
}

/// Every dependency the program uses (not development or build ones, which say what the tests
/// and the build talk to) against the catalogue.
pub(crate) fn dependencies(packages: &[PackageFact], cat: &Catalogue, uses: &mut Vec<UseFact>) {
    for pkg in packages {
        for dep in pkg.deps.iter().filter(|d| d.kind == DepKind::Normal) {
            if dep.member_root.is_some() {
                continue;
            }
            if let Some(p) = cat.dependency(pkg.ecosystem, &dep.name) {
                let mut ev = dep.evidence.clone();
                ev.detector = Arc::from("externals.dependency");
                ev.confidence = Confidence::Exact;
                uses.push(use_fact(p, UseVia::Dependency, ev));
            }
        }
    }
}

/// A module a source file imports.
#[derive(Debug, Clone)]
pub(crate) struct Import {
    /// The byte offset of the module's name.
    pub(crate) at: usize,
    /// The package (`@sendgrid/mail`, `stripe`) or the crate (`keyring`).
    pub(crate) package: String,
}

struct ImportPatterns {
    js: [Regex; 4],
    rust_path: Regex,
    rust_extern: Regex,
}

fn import_patterns() -> Option<&'static ImportPatterns> {
    static P: OnceLock<Option<ImportPatterns>> = OnceLock::new();
    P.get_or_init(|| {
        Some(ImportPatterns {
            js: [
                Regex::new(r#"\bfrom\s*['"]([^'"\n]+)['"]"#).ok()?,
                Regex::new(r#"\bimport\s*['"]([^'"\n]+)['"]"#).ok()?,
                Regex::new(r#"\bimport\s*\(\s*['"`]([^'"`\n$]+)['"`]\s*\)"#).ok()?,
                Regex::new(r#"\brequire\s*\(\s*['"`]([^'"`\n$]+)['"`]\s*\)"#).ok()?,
            ],
            rust_path: Regex::new(r"(?:^|[^A-Za-z0-9_:$])([A-Za-z_][A-Za-z0-9_]*)\s*::").ok()?,
            rust_extern: Regex::new(r"\b(?:extern\s+crate|use)\s+([A-Za-z_][A-Za-z0-9_]*)\s*;")
                .ok()?,
        })
    })
    .as_ref()
}

/// The npm package of an import specifier: `@scope/name` or `name`; `None` for a relative or
/// absolute path, a URL or a built-in module.
fn npm_package(spec: &str) -> Option<String> {
    if spec.starts_with(['.', '/', '#', '~']) || spec.contains(':') {
        return None;
    }
    let mut parts = spec.split('/');
    let first = parts.next()?;
    let name = if first.starts_with('@') {
        format!("{first}/{}", parts.next()?)
    } else {
        first.to_owned()
    };
    (!name.is_empty()).then_some(name)
}

/// The modules `src` imports, in order.
pub(crate) fn imports(src: &Source<'_>) -> Vec<Import> {
    let Some(p) = import_patterns() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    match src.lang {
        Lang::Js => {
            let text = src.lexed.no_comments.as_str();
            for re in &p.js {
                for c in re.captures_iter(text) {
                    let (Some(all), Some(spec)) = (c.get(0), c.get(1)) else {
                        continue;
                    };
                    if !src.lexed.is_code(all.start()) {
                        continue;
                    }
                    if let Some(package) = npm_package(spec.as_str()) {
                        out.push(Import {
                            at: spec.start(),
                            package,
                        });
                    }
                }
            }
        }
        Lang::Rust => {
            let code = src.lexed.code.as_str();
            for re in [&p.rust_path, &p.rust_extern] {
                for c in re.captures_iter(code) {
                    if let Some(name) = c.get(1) {
                        out.push(Import {
                            at: name.start(),
                            package: name.as_str().to_owned(),
                        });
                    }
                }
            }
        }
    }
    out.sort_by(|a, b| a.at.cmp(&b.at).then_with(|| a.package.cmp(&b.package)));
    out.dedup_by(|a, b| a.at == b.at && a.package == b.package);
    out
}

/// The catalogue product of an import, if any.
pub(crate) fn import_product<'c>(
    src: &Source<'_>,
    cat: &'c Catalogue,
    import: &Import,
) -> Option<&'c Record> {
    match src.lang {
        Lang::Js => cat.npm(&import.package),
        Lang::Rust => cat.rust_path(&import.package),
    }
}

/// The uses of catalogue products that `src`'s imports show: one per product and line.
pub(crate) fn import_uses(
    src: &Source<'_>,
    imports: &[Import],
    cat: &Catalogue,
    uses: &mut Vec<UseFact>,
) {
    let mut seen: Vec<(Arc<str>, u32)> = Vec::new();
    for import in imports {
        let Some(p) = import_product(src, cat, import) else {
            continue;
        };
        let line = src.lines.at(import.at);
        if seen.iter().any(|(id, l)| *id == p.id && *l == line.start) {
            continue;
        }
        seen.push((p.id.clone(), line.start));
        let matched = match src.lang {
            Lang::Js => format!("import {}", import.package),
            Lang::Rust => format!("use {}", import.package),
        };
        uses.push(use_fact(
            p,
            UseVia::Import,
            evidence(
                src.path,
                Some(line),
                &matched,
                "externals.import",
                Confidence::Heuristic,
            ),
        ));
    }
}

/// A URL-like text found in a string: `scheme://authority/path`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct UrlHit<'t> {
    /// The byte offset of the scheme in the scanned text.
    pub(crate) at: usize,
    /// The scheme, as written.
    pub(crate) scheme: &'t str,
    /// The host in lower case, without user information or port; empty when there is none.
    pub(crate) host: String,
    /// The path, up to the query or the end of the URL.
    pub(crate) path: &'t str,
}

/// Every `scheme://…` of `text`.
pub(crate) fn urls(text: &str) -> Vec<UrlHit<'_>> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(p) = text
        .get(from..)
        .and_then(|t| t.find("://"))
        .map(|p| from + p)
    {
        from = p + 3;
        // The scheme: letters, digits, `+`, `-` and `.` before `://`, starting with a letter.
        let mut s = p;
        while s > 0
            && bytes
                .get(s - 1)
                .is_some_and(|&b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
        {
            s -= 1;
        }
        while s < p && !bytes.get(s).is_some_and(u8::is_ascii_alphabetic) {
            s += 1;
        }
        if s == p || (s > 0 && bytes.get(s - 1).copied().is_some_and(is_ident_byte)) {
            continue;
        }
        let Some(scheme) = text.get(s..p) else {
            continue;
        };
        let rest = text.get(p + 3..).unwrap_or("");
        let auth_end = rest
            .find(|c: char| {
                matches!(
                    c,
                    '/' | '?'
                        | '#'
                        | '"'
                        | '\''
                        | '`'
                        | '\\'
                        | '$'
                        | '{'
                        | '}'
                        | '<'
                        | '>'
                        | ')'
                        | '('
                        | ','
                        | ';'
                ) || c.is_whitespace()
            })
            .unwrap_or(rest.len());
        let authority = rest.get(..auth_end).unwrap_or("");
        let after = rest.get(auth_end..).unwrap_or("");
        let path_end = after
            .find(|c: char| matches!(c, '?' | '#' | '"' | '\'' | '`' | '$') || c.is_whitespace())
            .unwrap_or(after.len());
        let path = if after.starts_with('/') {
            after.get(..path_end).unwrap_or("")
        } else {
            ""
        };
        out.push(UrlHit {
            at: s,
            scheme,
            host: host_of(authority),
            path,
        });
    }
    out
}

/// The host of a URL authority (`user:pw@Host.Example:443` gives `host.example`); empty when it
/// is not a host name or an address.
fn host_of(authority: &str) -> String {
    let after_user = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    let host = if after_user.starts_with('[') {
        after_user
            .find(']')
            .and_then(|e| after_user.get(..=e))
            .unwrap_or("")
    } else {
        after_user.split(':').next().unwrap_or("")
    };
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    let valid = host.starts_with('[')
        || (!host.is_empty()
            && !host.starts_with(['.', '-'])
            && host
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-'));
    if valid { host } else { String::new() }
}

/// Hosts that are never a system the code talks to: examples, loopback and literal addresses,
/// standards and schema hosts, licences, documentation and package registries.
const IGNORED_DOMAINS: [&str; 45] = [
    "example.com",
    "example.org",
    "example.net",
    "localhost",
    "w3.org",
    "schema.org",
    "json-schema.org",
    "schemastore.org",
    "xmlsoap.org",
    "purl.org",
    "xmlns.com",
    "ogp.me",
    "opensource.org",
    "apache.org",
    "creativecommons.org",
    "gnu.org",
    "spdx.org",
    "choosealicense.com",
    "mozilla.org",
    "readthedocs.io",
    "readthedocs.org",
    "docs.rs",
    "rust-lang.org",
    "stackoverflow.com",
    "wikipedia.org",
    "github.com",
    "githubusercontent.com",
    "npmjs.org",
    "npmjs.com",
    "yarnpkg.com",
    "crates.io",
    "pypi.org",
    "pythonhosted.org",
    "rubygems.org",
    "maven.org",
    "golang.org",
    "go.dev",
    "nuget.org",
    "jsr.io",
    "deno.land",
    "unpkg.com",
    "jsdelivr.net",
    "cdnjs.cloudflare.com",
    "packagist.org",
    "ietf.org",
];

/// Top-level domains reserved for examples and local names.
const IGNORED_TLDS: [&str; 6] = [
    "example",
    "test",
    "invalid",
    "localhost",
    "local",
    "internal",
];

/// The first labels of documentation and schema hosts.
const DOC_LABELS: [&str; 8] = [
    "docs",
    "doc",
    "developer",
    "developers",
    "learn",
    "help",
    "schemas",
    "schema",
];

/// Whether an unknown host is never reported.
pub(crate) fn ignored_host(host: &str) -> bool {
    if host.is_empty() || host.starts_with('[') || !host.contains('.') {
        return true;
    }
    if host.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
        // A literal address: loopback, private or public, it names no system.
        return true;
    }
    let tld = host.rsplit('.').next().unwrap_or("");
    if IGNORED_TLDS.contains(&tld) || !tld.bytes().all(|b| b.is_ascii_alphabetic()) {
        return true;
    }
    let first = host.split('.').next().unwrap_or("");
    if DOC_LABELS.contains(&first) {
        return true;
    }
    IGNORED_DOMAINS
        .iter()
        .any(|d| host == *d || host.strip_suffix(d).is_some_and(|head| head.ends_with('.')))
}

/// Whether a URL to an unknown host looks like an API: its first label is `api`, or its path
/// starts with `/api` or `/v1` to `/v9`.
fn looks_like_api(host: &str, path: &str) -> bool {
    if host.split('.').next() == Some("api") {
        return true;
    }
    let segment = path
        .trim_start_matches('/')
        .split(['/', '.'])
        .next()
        .unwrap_or("");
    segment == "api"
        || (segment.len() == 2
            && segment.starts_with('v')
            && segment
                .as_bytes()
                .get(1)
                .is_some_and(|b| (b'1'..=b'9').contains(b)))
}

/// The scheme text of `matched`: `scheme postgres://`.
fn scheme_matched(scheme: &str) -> String {
    format!("scheme {}://", scheme.to_ascii_lowercase())
}

/// The longest host name (RFC 1035), in bytes.
const MAX_HOST_LEN: usize = 253;

/// The host name that a literal holds and nothing else: its content trimmed, without one
/// `:port` (digits) at the end and a trailing dot, in lower case. `None` unless it has at least
/// two labels separated by dots, every label is letters, digits and hyphens and neither starts
/// nor ends with a hyphen, and the whole is at most 253 bytes.
pub(crate) fn bare_host(literal: &str) -> Option<String> {
    let mut host = literal.trim();
    if let Some((head, port)) = host.rsplit_once(':')
        && !port.is_empty()
        && port.bytes().all(|b| b.is_ascii_digit())
    {
        host = head;
    }
    let host = host.strip_suffix('.').unwrap_or(host);
    if host.len() > MAX_HOST_LEN {
        return None;
    }
    let mut labels = 0_usize;
    for label in host.split('.') {
        let fits = !label.is_empty()
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-');
        if !fits {
            return None;
        }
        labels += 1;
    }
    (labels >= 2).then(|| host.to_ascii_lowercase())
}

/// URL hosts, bare catalogue hosts where the code keeps or tests a host, and connection-string
/// schemes in the string literals of `src`.
pub(crate) fn string_uses(src: &Source<'_>, cat: &Catalogue, uses: &mut Vec<UseFact>) {
    let text = src.lexed.no_comments.as_str();
    for &(a, b) in &src.lexed.strings {
        let Some(content) = text.get(a..b) else {
            continue;
        };
        if !content.contains("://") {
            if let Some(host) = bare_host(content)
                && let Some(p) = cat.host(&host)
                && place::in_host_place(&src.lexed, a, b)
            {
                let lead = content.len() - content.trim_start().len();
                uses.push(host_use(p, src.path, src.lines.at(a + lead), &host));
            }
            continue;
        }
        for hit in urls(content) {
            let line = src.lines.at(a + hit.at);
            url_use(src.path, line, &hit, cat, uses, true);
        }
    }
}

/// Connection-string schemes in a deployment definition (a compose file); comment lines are
/// skipped.
pub(crate) fn text_schemes(path: &str, text: &str, cat: &Catalogue, uses: &mut Vec<UseFact>) {
    for (i, line) in text.split('\n').enumerate() {
        if line.trim_start().starts_with('#') || !line.contains("://") {
            continue;
        }
        let span = LineSpan {
            start: u32::try_from(i + 1).unwrap_or(u32::MAX),
            lines: 1,
        };
        for hit in urls(line) {
            url_use(path, span, &hit, cat, uses, false);
        }
    }
}

/// A use of the catalogue product `p` through its host `host`, written at `line` of `path`.
fn host_use(p: &Record, path: &str, line: LineSpan, host: &str) -> UseFact {
    use_fact(
        p,
        UseVia::Url,
        evidence(
            path,
            Some(line),
            host,
            "externals.host",
            Confidence::Heuristic,
        ),
    )
}

fn url_use(
    path: &str,
    line: LineSpan,
    hit: &UrlHit<'_>,
    cat: &Catalogue,
    uses: &mut Vec<UseFact>,
    hosts: bool,
) {
    let scheme = hit.scheme.to_ascii_lowercase();
    if scheme == "http" || scheme == "https" {
        if !hosts || hit.host.is_empty() {
            return;
        }
        if let Some(p) = cat.host(&hit.host) {
            uses.push(host_use(p, path, line, &hit.host));
        } else if !ignored_host(&hit.host) && looks_like_api(&hit.host, hit.path) {
            uses.push(UseFact {
                product: None,
                host: Some(Arc::from(hit.host.as_str())),
                name: Arc::from(hit.host.as_str()),
                category: ExternalCategory::ThirdPartyApi,
                via: UseVia::Url,
                relation: RelationKind::Calls,
                label: Arc::from(if scheme == "https" { "HTTPS" } else { "HTTP" }),
                evidence: evidence(
                    path,
                    Some(line),
                    &hit.host,
                    "externals.host",
                    Confidence::Guess,
                ),
            });
        }
        return;
    }
    if let Some(p) = cat.scheme(&scheme) {
        uses.push(use_fact(
            p,
            UseVia::ConnectionScheme,
            evidence(
                path,
                Some(line),
                &scheme_matched(&scheme),
                "externals.scheme",
                Confidence::Heuristic,
            ),
        ));
    }
}

struct CommandPatterns {
    rust: Regex,
    js: Regex,
}

fn command_patterns() -> Option<&'static CommandPatterns> {
    static P: OnceLock<Option<CommandPatterns>> = OnceLock::new();
    P.get_or_init(|| {
        Some(CommandPatterns {
            rust: Regex::new(r#"\bCommand\s*::\s*new\s*\(\s*"([^"\n]+)""#).ok()?,
            js: Regex::new(
                r#"\b(?:spawn|spawnSync|exec|execSync|execFile|execFileSync|execa|execaSync|execaCommand)\s*\(\s*['"`]([^'"`\n$]+)['"`]"#,
            )
            .ok()?,
        })
    })
    .as_ref()
}

/// The modules whose import makes `spawn` and `exec` in a JavaScript file run programs.
const PROCESS_MODULES: [&str; 4] = [
    "child_process",
    "execa",
    "cross-spawn",
    "node:child_process",
];

/// Programs of the catalogue that `src` runs ([`command_calls`]) or names by their executable's
/// file name ([`executable_names`]).
pub(crate) fn commands(
    src: &Source<'_>,
    imports: &[Import],
    cat: &Catalogue,
    uses: &mut Vec<UseFact>,
) {
    command_calls(src, imports, cat, uses);
    executable_names(src, cat, uses);
}

/// Programs of the catalogue that `src` starts by name: `Command::new("git")` in Rust, and in a
/// JavaScript file that imports a process module, `spawn`, `exec` and their kin.
fn command_calls(src: &Source<'_>, imports: &[Import], cat: &Catalogue, uses: &mut Vec<UseFact>) {
    let Some(p) = command_patterns() else {
        return;
    };
    let re = match src.lang {
        Lang::Rust => &p.rust,
        Lang::Js => {
            let spawns = imports
                .iter()
                .any(|i| PROCESS_MODULES.contains(&i.package.as_str()))
                || src.lexed.no_comments.contains("node:child_process");
            if !spawns {
                return;
            }
            &p.js
        }
    };
    let text = src.lexed.no_comments.as_str();
    for c in re.captures_iter(text) {
        let (Some(all), Some(arg)) = (c.get(0), c.get(1)) else {
            continue;
        };
        if !src.lexed.is_code(all.start()) {
            continue;
        }
        let first = arg.as_str().split_whitespace().next().unwrap_or("");
        let program = first.rsplit(['/', '\\']).next().unwrap_or(first);
        let program = program.strip_suffix(".exe").unwrap_or(program);
        if let Some(prod) = cat.command(program) {
            uses.push(use_fact(
                prod,
                UseVia::Command,
                evidence(
                    src.path,
                    Some(src.lines.at(arg.start())),
                    &format!("runs {program}"),
                    "externals.command",
                    Confidence::Heuristic,
                ),
            ));
        }
    }
}

/// The suffix of an executable's file name on Windows.
const EXE: &str = ".exe";

/// The last part of a literal: what follows its last slash or backslash.
fn last_part(literal: &str) -> &str {
    literal.rsplit(['/', '\\']).next().unwrap_or(literal)
}

/// The program an executable's file name names: `git` for `git.exe` in any letter case, the
/// file name being the last part of `literal` (after its last slash or backslash); `None` when
/// that part is not `<name>.exe` with a name.
pub(crate) fn executable_of(literal: &str) -> Option<String> {
    let lower = last_part(literal).to_ascii_lowercase();
    let name = lower.strip_suffix(EXE)?;
    (!name.is_empty()).then(|| name.to_owned())
}

/// Programs of the catalogue that the string literals of `src` name by their executable's file
/// name (`"git.exe"`, `"C:\\Program Files\\Git\\cmd\\git.exe"`): one use per line and
/// product, and none on a line where a command call already runs the product. Comments and test
/// code never count: the lexer gives only the literals of code, and test items are blanked
/// before it runs.
fn executable_names(src: &Source<'_>, cat: &Catalogue, uses: &mut Vec<UseFact>) {
    let text = src.lexed.no_comments.as_str();
    let mut seen: Vec<(Arc<str>, u32)> = Vec::new();
    for &(a, b) in &src.lexed.strings {
        let Some(content) = text.get(a..b) else {
            continue;
        };
        let Some(program) = executable_of(content) else {
            continue;
        };
        let Some(prod) = cat.command(&program) else {
            continue;
        };
        // The line of the file name itself, for a literal that spans lines.
        let line = src
            .lines
            .at(a + content.len().saturating_sub(last_part(content).len()));
        let started = uses.iter().any(|u| {
            u.via == UseVia::Command
                && u.product.as_ref() == Some(&prod.id)
                && u.evidence.path.as_ref() == src.path
                && u.evidence.lines == Some(line)
        });
        if started
            || seen
                .iter()
                .any(|(id, l)| *id == prod.id && *l == line.start)
        {
            continue;
        }
        seen.push((prod.id.clone(), line.start));
        uses.push(use_fact(
            prod,
            UseVia::Command,
            evidence(
                src.path,
                Some(line),
                &format!("names {program}{EXE}"),
                "externals.command",
                Confidence::Heuristic,
            ),
        ));
    }
}

#[cfg(test)]
mod tests;
