//! The checks `--check` runs over a run's pictures. A check returns what it saw when it passes
//! and why when it fails; the visual fixes register theirs here.

use std::collections::BTreeMap;

use crate::run::{Capture, Config};

/// A check: its name and what it judges of the run's captures.
pub(crate) type Check = (
    &'static str,
    fn(&Config, &[Capture]) -> Result<String, String>,
);

/// Every registered check, in the order they run.
pub(crate) const CHECKS: &[Check] = &[
    ("pictures have the window's size and are not flat", sizes),
    ("every name of the table written once", names),
    ("no toast in a state that raises none", toasts),
];

/// Every capture is the window's size times its scale factor, and not one flat colour; the file
/// on disk says the same size.
fn sizes(_: &Config, captures: &[Capture]) -> Result<String, String> {
    let mut wrong = Vec::new();
    for c in captures {
        let want = (
            (c.window.0 * c.scale).round() as u32,
            (c.window.1 * c.scale).round() as u32,
        );
        let on_disk =
            image::image_dimensions(&c.path).map_err(|e| format!("{}: {e}", c.path.display()))?;
        if c.pixels != want || on_disk != want {
            wrong.push(format!(
                "{} is {}x{} ({}x{} on disk), not {}x{}",
                c.state.name, c.pixels.0, c.pixels.1, on_disk.0, on_disk.1, want.0, want.1
            ));
        }
        if c.flat {
            wrong.push(format!("{} is one flat colour", c.state.name));
        }
    }
    if wrong.is_empty() {
        Ok(format!("{} pictures", captures.len()))
    } else {
        Err(wrong.join("; "))
    }
}

/// The run wrote each state of its table once, and nothing else.
fn names(cfg: &Config, captures: &[Capture]) -> Result<String, String> {
    let mut written: BTreeMap<&str, usize> = BTreeMap::new();
    for c in captures {
        *written.entry(c.state.name).or_default() += 1;
    }
    let mut wrong = Vec::new();
    let expected = cfg.states();
    for s in &expected {
        match written.get(s.name) {
            None => wrong.push(format!("{} was not written", s.name)),
            Some(1) => {}
            Some(n) => wrong.push(format!("{} was written {n} times", s.name)),
        }
    }
    for name in written.keys() {
        if !expected.iter().any(|s| s.name == *name) {
            wrong.push(format!("{name} is not in this run's table"));
        }
    }
    if wrong.is_empty() {
        Ok(format!("{} names", expected.len()))
    } else {
        Err(wrong.join("; "))
    }
}

/// A toast shows only in a state that raises one.
fn toasts(_: &Config, captures: &[Capture]) -> Result<String, String> {
    let wrong: Vec<String> = captures
        .iter()
        .filter(|c| c.toasts > 0 && !c.state.toast)
        .map(|c| format!("{} shows {} toast(s)", c.state.name, c.toasts))
        .collect();
    if wrong.is_empty() {
        let raised = captures.iter().filter(|c| c.state.toast).count();
        Ok(format!("{raised} state(s) raise one"))
    } else {
        Err(wrong.join("; "))
    }
}

/// Runs every check, prints one line for each and says whether all passed.
pub(crate) fn run_all(cfg: &Config, captures: &[Capture]) -> bool {
    let mut ok = true;
    for (name, check) in CHECKS {
        match check(cfg, captures) {
            Ok(saw) => println!("check ok     {name}: {saw}"),
            Err(why) => {
                ok = false;
                println!("check FAILED {name}: {why}");
            }
        }
    }
    ok
}
