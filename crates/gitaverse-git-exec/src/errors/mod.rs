//! Classification of failed git invocations.

mod stderr_classifier;

#[cfg(test)]
mod tests;

pub use stderr_classifier::{
    StderrClassifier, StderrInput, StderrMatcher, StderrPredicate, default_stderr_matchers,
    js_regex,
};
