//! Skipping tests that need a git version, an operating system or a tool (port of `skip.ts`).
//!
//! The Rust test harness has no runtime skip, so the helpers return a [`Skip`] instead of
//! marking the running test: the test reports it and returns early.
//!
//! ```
//! use gitaverse_git_fixtures::skip_unless_os;
//!
//! if let Some(skip) = skip_unless_os(&["win32"]) {
//!     skip.report();
//!     return;
//! }
//! ```
//!
//! The predicates ([`git_satisfies`], [`is_os`], [`has_tool`]) serve conditions computed once,
//! like TypeScript's `describe.skipIf`.

use std::collections::HashMap;
use std::fmt;
use std::process::{Command, Stdio};
use std::sync::{Mutex, OnceLock, PoisonError};

use gitaverse_kernel::Result;

use crate::error::invalid;

/// A git version, `[major, minor, patch]`.
pub type Version = [u64; 3];

/// Why a test must be skipped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skip {
    reason: String,
}

impl Skip {
    /// The reason (`requires git >=2.39 (found 2.34.1)`).
    pub fn reason(&self) -> &str {
        &self.reason
    }

    /// Prints `skipped: <reason>` to stderr (shown with `--nocapture` or when the test fails).
    #[expect(clippy::print_stderr, reason = "the test harness has no skip channel")]
    pub fn report(&self) {
        eprintln!("skipped: {}", self.reason);
    }
}

impl fmt::Display for Skip {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.reason)
    }
}

fn digits_at(s: &[u8], start: usize) -> usize {
    s[start..].iter().take_while(|b| b.is_ascii_digit()).count()
}

fn number(s: &[u8]) -> u64 {
    // Only ASCII digits, so the sole failure is overflow.
    std::str::from_utf8(s)
        .ok()
        .and_then(|t| t.parse().ok())
        .unwrap_or(u64::MAX)
}

/// Parses `git version 2.43.0`, `git version 2.39.2.windows.1` or Apple's variant to
/// `[2, 43, 0]` (the first `<n>.<n>[.<n>]` in the text; a missing patch is 0).
pub fn parse_git_version(output: &str) -> Option<Version> {
    let s = output.as_bytes();
    for start in 0..s.len() {
        let major = digits_at(s, start);
        if major == 0 {
            continue;
        }
        let dot = start + major;
        if s.get(dot) != Some(&b'.') {
            continue;
        }
        let minor = digits_at(s, dot + 1);
        if minor == 0 {
            continue;
        }
        let after = dot + 1 + minor;
        let patch = if s.get(after) == Some(&b'.') {
            match digits_at(s, after + 1) {
                0 => 0,
                n => number(&s[after + 1..after + 1 + n]),
            }
        } else {
            0
        };
        return Some([number(&s[start..dot]), number(&s[dot + 1..after]), patch]);
    }
    None
}

#[derive(Clone, Copy)]
enum Op {
    Ge,
    Gt,
    Le,
    Lt,
    Eq,
}

fn comparator(c: &str) -> Result<(Op, Version)> {
    let (op, rest) = [
        (">=", Op::Ge),
        ("<=", Op::Le),
        (">", Op::Gt),
        ("<", Op::Lt),
        ("=", Op::Eq),
    ]
    .iter()
    .find_map(|(prefix, op)| c.strip_prefix(prefix).map(|r| (*op, r)))
    .unwrap_or((Op::Ge, c));
    let parts: Vec<&str> = rest.split('.').collect();
    let valid = (1..=3).contains(&parts.len())
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));
    if !valid {
        return Err(invalid(format!("invalid version comparator {c:?}")));
    }
    let mut target = [0u64; 3];
    for (slot, p) in target.iter_mut().zip(&parts) {
        *slot = number(p.as_bytes());
    }
    Ok((op, target))
}

/// Tests a version against a range. A range is one or more `||` separated alternatives; each
/// is a list of space (or comma) separated comparators: `>=2.39`, `>2.30.1`, `<=2.45`, `<3`,
/// `=2.43.0`. A bare version (`2.39`) means "at least".
///
/// # Errors
///
/// [`ErrorCode::InvalidArgument`](gitaverse_kernel::ErrorCode::InvalidArgument) on a malformed
/// comparator that is evaluated (alternatives and comparators short-circuit, as in TypeScript).
pub fn version_satisfies(version: Version, range: &str) -> Result<bool> {
    'alternatives: for alt in range.split("||") {
        for c in alt
            .split(|ch: char| ch.is_whitespace() || ch == ',')
            .filter(|c| !c.is_empty())
        {
            let (op, target) = comparator(c)?;
            let ord = version.cmp(&target);
            let holds = match op {
                Op::Ge => ord.is_ge(),
                Op::Gt => ord.is_gt(),
                Op::Le => ord.is_le(),
                Op::Lt => ord.is_lt(),
                Op::Eq => ord.is_eq(),
            };
            if !holds {
                continue 'alternatives;
            }
        }
        return Ok(true);
    }
    Ok(false)
}

fn version_cache() -> &'static Mutex<HashMap<String, Option<Version>>> {
    static CACHE: OnceLock<Mutex<HashMap<String, Option<Version>>>> = OnceLock::new();
    CACHE.get_or_init(Mutex::default)
}

fn default_git() -> String {
    std::env::var("GITAVERSE_TEST_GIT").unwrap_or_else(|_| "git".to_owned())
}

/// Installed git version (of `git`, default `GITAVERSE_TEST_GIT` then `git` from `PATH`), or
/// `None` when it cannot be run. Cached per executable.
pub fn installed_git_version(git: Option<&str>) -> Option<Version> {
    let git = git.map_or_else(default_git, str::to_owned);
    let mut cache = version_cache()
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if let Some(v) = cache.get(&git) {
        return *v;
    }
    let v = Command::new(&git)
        .arg("--version")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| parse_git_version(&String::from_utf8_lossy(&o.stdout)));
    cache.insert(git, v);
    v
}

/// True when the installed git (or `git`) satisfies `range`. Panics, like a failed assertion,
/// on a malformed range.
pub fn git_satisfies(range: &str, git: Option<&str>) -> bool {
    installed_git_version(git).is_some_and(|v| match version_satisfies(v, range) {
        Ok(ok) => ok,
        Err(e) => panic!("{}", e.message().fallback),
    })
}

/// The running platform in Node.js `process.platform` vocabulary (`linux`, `darwin`, `win32`,
/// `freebsd`, ...), so ranges and test names match TypeScript.
pub fn current_platform() -> &'static str {
    match std::env::consts::OS {
        "windows" => "win32",
        "macos" => "darwin",
        "solaris" | "illumos" => "sunos",
        other => other,
    }
}

/// True when the running platform (see [`current_platform`]) is one of `os`.
pub fn is_os(os: &[&str]) -> bool {
    os.contains(&current_platform())
}

/// True when `<name> --version` runs successfully.
pub fn has_tool(name: &str) -> bool {
    Command::new(name)
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// A [`Skip`] unless the installed git satisfies `range` (for example `>=2.39`).
#[must_use]
pub fn skip_unless_git(range: &str) -> Option<Skip> {
    if git_satisfies(range, None) {
        return None;
    }
    let found = installed_git_version(None).map_or_else(
        || "none".to_owned(),
        |v| format!("{}.{}.{}", v[0], v[1], v[2]),
    );
    Some(Skip {
        reason: format!("requires git {range} (found {found})"),
    })
}

/// A [`Skip`] unless the platform is one of `os` (Node.js names, see [`current_platform`]).
#[must_use]
pub fn skip_unless_os(os: &[&str]) -> Option<Skip> {
    if is_os(os) {
        return None;
    }
    Some(Skip {
        reason: format!(
            "requires {} (running on {})",
            os.join(" or "),
            current_platform()
        ),
    })
}

/// A [`Skip`] unless the external tool `name` (for example `gpg`) is installed.
#[must_use]
pub fn skip_unless_tool(name: &str) -> Option<Skip> {
    if has_tool(name) {
        return None;
    }
    Some(Skip {
        reason: format!("requires the {name} tool"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use gitaverse_kernel::ErrorCode;
    use proptest::prelude::*;

    // parseGitVersion

    #[test]
    fn git_version_2_43_0() {
        assert_eq!(parse_git_version("git version 2.43.0"), Some([2, 43, 0]));
    }

    #[test]
    fn git_version_2_39_2_windows_1() {
        assert_eq!(
            parse_git_version("git version 2.39.2.windows.1"),
            Some([2, 39, 2])
        );
    }

    #[test]
    fn git_version_2_37_1_apple_git_137_1() {
        assert_eq!(
            parse_git_version("git version 2.37.1 (Apple Git-137.1)"),
            Some([2, 37, 1])
        );
    }

    #[test]
    fn git_version_2_40() {
        assert_eq!(parse_git_version("git version 2.40"), Some([2, 40, 0]));
    }

    #[test]
    fn returns_none_for_output_without_a_version() {
        assert_eq!(parse_git_version("command not found"), None);
        assert_eq!(parse_git_version(""), None);
        assert_eq!(parse_git_version("1. 2.x"), None);
        assert_eq!(parse_git_version("v12a3.4"), Some([3, 4, 0]));
    }

    // versionSatisfies

    const ROWS: [(&str, bool); 17] = [
        (">=2.39", true),
        (">=2.43.0", true),
        (">=2.43.1", false),
        (">2.43", false),
        (">2.42.9", true),
        ("<=2.43", true),
        ("<2.43", false),
        ("<3", true),
        ("=2.43.0", true),
        ("=2.43.1", false),
        ("2.39", true),
        ("2.44", false),
        (">=2.30 <2.40", false),
        (">=2.30 <2.50", true),
        (">=2.30, <2.50", true),
        ("<2.0 || >=2.43", true),
        ("<2.0 || >=2.44", false),
    ];

    macro_rules! satisfies_rows {
        ($($name:ident => $i:expr),* $(,)?) => {
            $(
                #[test]
                fn $name() {
                    let (range, expected) = ROWS[$i];
                    assert_eq!(version_satisfies([2, 43, 0], range).unwrap(), expected, "{range}");
                }
            )*
        };
    }

    satisfies_rows! {
        v2_43_0_against_ge_2_39_is_true => 0,
        v2_43_0_against_ge_2_43_0_is_true => 1,
        v2_43_0_against_ge_2_43_1_is_false => 2,
        v2_43_0_against_gt_2_43_is_false => 3,
        v2_43_0_against_gt_2_42_9_is_true => 4,
        v2_43_0_against_le_2_43_is_true => 5,
        v2_43_0_against_lt_2_43_is_false => 6,
        v2_43_0_against_lt_3_is_true => 7,
        v2_43_0_against_eq_2_43_0_is_true => 8,
        v2_43_0_against_eq_2_43_1_is_false => 9,
        v2_43_0_against_2_39_is_true => 10,
        v2_43_0_against_2_44_is_false => 11,
        v2_43_0_against_ge_2_30_lt_2_40_is_false => 12,
        v2_43_0_against_ge_2_30_lt_2_50_is_true => 13,
        v2_43_0_against_ge_2_30_comma_lt_2_50_is_true => 14,
        v2_43_0_against_lt_2_0_or_ge_2_43_is_true => 15,
        v2_43_0_against_lt_2_0_or_ge_2_44_is_false => 16,
    }

    fn rejects(range: &str) {
        let e = version_satisfies([2, 43, 0], range).unwrap_err();
        assert_eq!(e.code(), ErrorCode::InvalidArgument);
        assert!(e.to_string().contains("invalid version comparator"));
    }

    #[test]
    fn rejects_the_malformed_comparator_caret_2_39() {
        rejects("^2.39");
    }

    #[test]
    fn rejects_the_malformed_comparator_ge_abc() {
        rejects(">=abc");
    }

    #[test]
    fn rejects_the_malformed_comparator_ge_2_dot() {
        rejects(">=2.");
    }

    #[test]
    fn rejects_the_malformed_comparator_tilde_1() {
        rejects("~1");
    }

    proptest! {
        #[test]
        fn property_ge_and_lt_partition_all_versions(
            a in proptest::array::uniform3(0u64..=50),
            b in proptest::array::uniform3(0u64..=50),
        ) {
            let range = format!("{}.{}.{}", b[0], b[1], b[2]);
            let ge = version_satisfies(a, &format!(">={range}")).unwrap();
            let lt = version_satisfies(a, &format!("<{range}")).unwrap();
            prop_assert_eq!(ge, !lt);
        }
    }

    // skip helpers (pure part; the ones that spawn git are in tests/skip_int.rs)

    #[test]
    fn skip_unless_os_skips_on_another_platform() {
        let skip = skip_unless_os(&["aix", "sunos"]).unwrap();
        assert_eq!(
            skip.reason(),
            format!("requires aix or sunos (running on {})", current_platform())
        );
        assert_eq!(skip.to_string(), skip.reason());
        skip.report();
        assert!(skip_unless_os(&[current_platform()]).is_none());
    }

    #[test]
    fn is_os_matches_the_running_platform() {
        assert!(is_os(&[current_platform()]));
        assert!(!is_os(&[]));
        assert_eq!(
            current_platform(),
            if cfg!(windows) {
                "win32"
            } else if cfg!(target_os = "macos") {
                "darwin"
            } else {
                std::env::consts::OS
            }
        );
    }
}
