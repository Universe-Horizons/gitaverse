//! The test-only steps of `cargo xtask measure-memory` ([`MemoryScript`]): once every launch
//! folder is open, the script drives the store (select a file, close and reopen a tab, visit
//! the tabs) and reports each step as a line `<step> <event>` appended to the sync file. It
//! then waits until `<sync>.go` holds a number at least `<step>`: the task has measured the
//! app and lets it go on. The steps are store calls, not clicks, so they do not depend on the
//! layout of the window. Off unless `GITAVERSE_MEMORY_SCRIPT` and `GITAVERSE_MEMORY_SYNC` are
//! set.

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gitaverse_ui_model::{AppState, AppStore, FileChange, FileSource};
use gpui::BackgroundExecutor;

use crate::launch::{MemoryKnobs, MemoryScript};

/// How often the script looks at the store and at the go file.
const POLL: Duration = Duration::from_millis(100);
/// How long the launch folders may take to open (a whole 1M-commit history included).
const READY_TIMEOUT: Duration = Duration::from_mins(30);
/// How long one step (a diff, a reopen) may take.
const STEP_TIMEOUT: Duration = Duration::from_mins(10);
/// How long the script waits for the task's go before it gives up.
const GO_TIMEOUT: Duration = Duration::from_mins(30);
/// How long each tab of `visit-tabs` stays shown.
const VISIT_PAUSE: Duration = Duration::from_millis(500);

/// Starts the script of `knobs` on `executor`, for `launched` launch folders. Nothing happens
/// without a script and a sync file.
pub(crate) fn start(
    knobs: &MemoryKnobs,
    launched: usize,
    store: Arc<AppStore>,
    executor: &BackgroundExecutor,
) {
    let (Some(script), Some(sync)) = (knobs.script.clone(), knobs.sync.clone()) else {
        return;
    };
    let runner = Runner {
        store,
        executor: executor.clone(),
        sync,
        step: 0,
    };
    executor
        .spawn(async move {
            if let Err(reason) = runner.run(script, launched).await {
                tracing::error!(reason, "desktop.memoryScript.failed");
            }
        })
        .detach();
}

struct Runner {
    store: Arc<AppStore>,
    executor: BackgroundExecutor,
    sync: PathBuf,
    step: u32,
}

/// Whether every one of `launched` folders is open and the active tab has its history.
fn all_open(s: &AppState, launched: usize) -> bool {
    let open = s.tabs.iter().filter(|t| t.repo_id.is_some()).count();
    open >= launched.max(1) && s.op.is_none() && s.repo.is_some()
}

/// The go number of a `<sync>.go` text (0 while it is missing or not a number).
pub(crate) fn go_number(text: &str) -> u32 {
    text.trim().parse().unwrap_or(0)
}

fn go_file(sync: &Path) -> PathBuf {
    let mut name = sync.as_os_str().to_owned();
    name.push(".go");
    PathBuf::from(name)
}

impl Runner {
    async fn run(mut self, script: MemoryScript, launched: usize) -> Result<(), String> {
        self.until(READY_TIMEOUT, |s| all_open(s, launched)).await?;
        let s = self.store.state();
        self.report(&format!("ready {} {}", s.tabs.len(), s.commits.len()))
            .await?;
        match script {
            MemoryScript::Ready => Ok(()),
            MemoryScript::Refresh => {
                let wip = self.store.state().wip.clone();
                self.until(STEP_TIMEOUT, |s| s.wip != wip).await?;
                let commits = self.store.state().commits.len();
                self.report(&format!("refreshed {commits}")).await
            }
            MemoryScript::Select(paths) => {
                self.store.select_wip();
                for path in paths {
                    self.select(&path).await?;
                }
                Ok(())
            }
            MemoryScript::Cycle(n) => self.cycle(n).await,
            MemoryScript::VisitTabs => {
                let tabs = self.store.state().tabs.len();
                for i in (0..tabs).chain([0]) {
                    self.store.activate_tab(i);
                    self.executor.timer(VISIT_PAUSE).await;
                }
                self.report(&format!("visited {tabs}")).await
            }
        }
    }

    /// Selects the working-copy file `path` and reports once its diff is loaded.
    async fn select(&mut self, path: &str) -> Result<(), String> {
        let file = self
            .store
            .state()
            .wip
            .iter()
            .find(|f| f.p == path)
            .map(|f| FileChange {
                p: f.p.clone(),
                s: f.s,
            })
            .ok_or_else(|| format!("{path} is not a working-copy file"))?;
        self.store.select_file(&file, FileSource::Wip, None);
        self.until(STEP_TIMEOUT, |s| {
            s.sel_file.as_ref().is_some_and(|f| f.p == path)
                && s.diff
                    .as_ref()
                    .is_some_and(|d| !d.loading && (d.data.is_some() || d.error.is_some()))
        })
        .await?;
        self.report(&format!("selected {path}")).await
    }

    /// Closes the repository's tab and opens the folder again (as from the recents), `n` times.
    async fn cycle(&mut self, n: u32) -> Result<(), String> {
        let path = self
            .store
            .state()
            .repo
            .as_ref()
            .map(|r| r.path.clone())
            .ok_or("no repository is open")?;
        for i in 1..=n {
            let active = self.store.state().active;
            self.store.close_tab(active);
            self.until(STEP_TIMEOUT, |s| {
                s.tabs.get(s.active).is_some_and(|t| t.repo_id.is_none())
            })
            .await?;
            self.report(&format!("closed {i}")).await?;
            if !self.store.open_repository(path.clone()).await {
                return Err(format!("could not reopen {path}"));
            }
            self.until(STEP_TIMEOUT, |s| all_open(s, 1)).await?;
            self.report(&format!("opened {i}")).await?;
        }
        Ok(())
    }

    /// Waits until `done` holds for the store's state.
    async fn until(
        &self,
        timeout: Duration,
        done: impl Fn(&AppState) -> bool,
    ) -> Result<(), String> {
        let started = Instant::now();
        while !done(&self.store.state()) {
            if started.elapsed() > timeout {
                return Err(format!("step {} timed out", self.step + 1));
            }
            self.executor.timer(POLL).await;
        }
        Ok(())
    }

    /// Appends the next step's line to the sync file and waits for the task's go.
    async fn report(&mut self, event: &str) -> Result<(), String> {
        self.step += 1;
        let line = format!("{} {event}\n", self.step);
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.sync)
            .and_then(|mut f| f.write_all(line.as_bytes()))
            .map_err(|e| format!("write {}: {e}", self.sync.display()))?;
        let go = go_file(&self.sync);
        let started = Instant::now();
        while go_number(&std::fs::read_to_string(&go).unwrap_or_default()) < self.step {
            if started.elapsed() > GO_TIMEOUT {
                return Err(format!("no go for step {}", self.step));
            }
            self.executor.timer(POLL).await;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_go_file_sits_next_to_the_sync_file() {
        assert_eq!(
            go_file(Path::new("/tmp/m/sync")),
            PathBuf::from("/tmp/m/sync.go")
        );
        assert_eq!(go_number("3\n"), 3);
        assert_eq!(go_number(""), 0);
        assert_eq!(go_number("x"), 0);
    }
}
