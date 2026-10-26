//! Matching of spawned processes against scripted expectations (port of
//! `process/argv-matcher.ts`).

use std::fmt;
use std::sync::Arc;

use gitaverse_ports::ProcessSpec;
use regex::Regex;

/// One argument pattern: an exact string or a regular expression searched in the argument.
#[derive(Debug, Clone)]
pub enum ArgvToken {
    /// The argument must equal this.
    Exact(String),
    /// The argument must contain a match.
    Pattern(Regex),
}

impl ArgvToken {
    /// A regular-expression token; panics for an invalid expression.
    pub fn regex(pattern: &str) -> Self {
        Self::Pattern(Regex::new(pattern).unwrap_or_else(|e| panic!("invalid argv regex: {e}")))
    }

    fn matches(&self, value: &str) -> bool {
        match self {
            Self::Exact(s) => s == value,
            Self::Pattern(re) => re.is_match(value),
        }
    }
}

impl From<&str> for ArgvToken {
    fn from(s: &str) -> Self {
        Self::Exact(s.to_owned())
    }
}

impl From<String> for ArgvToken {
    fn from(s: String) -> Self {
        Self::Exact(s)
    }
}

impl From<Regex> for ArgvToken {
    fn from(re: Regex) -> Self {
        Self::Pattern(re)
    }
}

impl fmt::Display for ArgvToken {
    /// `"exact"` (JSON-quoted) or `/pattern/`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Exact(s) => write!(f, "{}", serde_json::to_string(s).unwrap_or_default()),
            Self::Pattern(re) => write!(f, "/{}/", re.as_str()),
        }
    }
}

/// Detailed matcher: argument tokens plus optional executable and cwd constraints.
#[derive(Debug, Clone, Default)]
pub struct ArgvMatcherSpec {
    /// Tokens that must appear as one contiguous run of `args` (all of `args` when `exact`).
    pub args: Vec<ArgvToken>,
    /// Require `args` to match the tokens exactly (same length).
    pub exact: bool,
    /// Constraint on the executable path.
    pub executable: Option<ArgvToken>,
    /// Constraint on the working directory (a spec without cwd does not match).
    pub cwd: Option<ArgvToken>,
}

type SpecPredicate = Arc<dyn Fn(&ProcessSpec) -> bool + Send + Sync>;

/// Which processes a scripted response applies to:
///
/// - tokens: they must occur as a contiguous run anywhere in `args`, so
///   `["status", "--porcelain=v2"]` matches `git -c core.quotepath=off status --porcelain=v2 -z`;
/// - an [`ArgvMatcherSpec`];
/// - a predicate over the whole spec.
#[derive(Clone)]
pub enum ArgvMatcher {
    /// A contiguous run of `args`.
    Tokens(Vec<ArgvToken>),
    /// Detailed constraints.
    Spec(ArgvMatcherSpec),
    /// Any condition.
    Predicate(SpecPredicate),
}

impl ArgvMatcher {
    /// A predicate matcher.
    pub fn predicate(f: impl Fn(&ProcessSpec) -> bool + Send + Sync + 'static) -> Self {
        Self::Predicate(Arc::new(f))
    }
}

impl fmt::Debug for ArgvMatcher {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&describe_matcher(self))
    }
}

impl<const N: usize> From<[&str; N]> for ArgvMatcher {
    fn from(tokens: [&str; N]) -> Self {
        Self::Tokens(tokens.iter().map(|t| ArgvToken::from(*t)).collect())
    }
}

impl From<&[&str]> for ArgvMatcher {
    fn from(tokens: &[&str]) -> Self {
        Self::Tokens(tokens.iter().map(|t| ArgvToken::from(*t)).collect())
    }
}

impl From<Vec<ArgvToken>> for ArgvMatcher {
    fn from(tokens: Vec<ArgvToken>) -> Self {
        Self::Tokens(tokens)
    }
}

impl From<ArgvMatcherSpec> for ArgvMatcher {
    fn from(spec: ArgvMatcherSpec) -> Self {
        Self::Spec(spec)
    }
}

fn run_matches(tokens: &[ArgvToken], args: &[String], at: usize) -> bool {
    tokens
        .iter()
        .enumerate()
        .all(|(i, t)| args.get(at + i).is_some_and(|a| t.matches(a)))
}

/// True when `tokens` occur contiguously in `args` (or equal `args` when `exact`).
pub fn args_match(tokens: &[ArgvToken], args: &[String], exact: bool) -> bool {
    if exact {
        return tokens.len() == args.len() && run_matches(tokens, args, 0);
    }
    if tokens.is_empty() {
        return true;
    }
    (0..=args.len().saturating_sub(tokens.len()))
        .any(|at| at + tokens.len() <= args.len() && run_matches(tokens, args, at))
}

/// True when `spec` satisfies `matcher`.
pub fn matches_spec(matcher: &ArgvMatcher, spec: &ProcessSpec) -> bool {
    match matcher {
        ArgvMatcher::Predicate(p) => p(spec),
        ArgvMatcher::Tokens(tokens) => args_match(tokens, &spec.args, false),
        ArgvMatcher::Spec(m) => {
            if let Some(exe) = &m.executable
                && !exe.matches(&spec.executable.to_string_lossy())
            {
                return false;
            }
            if let Some(cwd) = &m.cwd {
                match &spec.cwd {
                    Some(dir) if cwd.matches(&dir.to_string_lossy()) => {}
                    _ => return false,
                }
            }
            args_match(&m.args, &spec.args, m.exact)
        }
    }
}

fn show(tokens: &[ArgvToken]) -> String {
    let parts: Vec<String> = tokens.iter().map(ToString::to_string).collect();
    format!("[{}]", parts.join(", "))
}

/// Human-readable form of a matcher for failure messages.
pub fn describe_matcher(matcher: &ArgvMatcher) -> String {
    match matcher {
        ArgvMatcher::Predicate(_) => "<predicate>".to_owned(),
        ArgvMatcher::Tokens(tokens) => show(tokens),
        ArgvMatcher::Spec(m) => {
            let plain = |t: &ArgvToken| match t {
                ArgvToken::Exact(s) => s.clone(),
                ArgvToken::Pattern(re) => format!("/{}/", re.as_str()),
            };
            let mut parts = Vec::new();
            if let Some(exe) = &m.executable {
                parts.push(format!("executable={}", plain(exe)));
            }
            if let Some(cwd) = &m.cwd {
                parts.push(format!("cwd={}", plain(cwd)));
            }
            parts.push(format!(
                "{}args={}",
                if m.exact { "exact " } else { "" },
                show(&m.args)
            ));
            format!("{{ {} }}", parts.join(", "))
        }
    }
}

/// `executable arg1 arg2` with JSON quoting where needed, for failure messages.
pub fn describe_spec(spec: &ProcessSpec) -> String {
    let quote = |s: &str| {
        let plain = !s.is_empty()
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || "_./:=@+-".contains(c));
        if plain {
            s.to_owned()
        } else {
            serde_json::to_string(s).unwrap_or_default()
        }
    };
    std::iter::once(spec.executable.to_string_lossy().into_owned())
        .chain(spec.args.iter().cloned())
        .map(|s| quote(&s))
        .collect::<Vec<_>>()
        .join(" ")
}
