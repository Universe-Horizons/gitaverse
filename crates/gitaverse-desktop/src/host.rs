//! The window half of the bridge (TS `electron/main.ts` `launchPaths`, `pickFolder` and
//! `openTerminal`): a [`WindowHost`] for `gitaverse_ui_repo::RepoBridge`.
//!
//! The bridge calls it from any thread (the store's futures run on GPUI's background executor),
//! but the folder picker is a platform dialog that only the foreground may open. So
//! [`DesktopHost::pick_folder`] sends a [`HostRequest`] over a channel, and
//! [`serve_host_requests`] answers it on the foreground with `App::prompt_for_paths`.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use async_channel::{Receiver, Sender};
use gitaverse_kernel::BoxFuture;
use gitaverse_ui_model::BridgeResult;
use gitaverse_ui_repo::{WindowHost, unavailable};
use gpui::{App, BackgroundExecutor, PathPromptOptions, Task};

use crate::terminal::{self, Candidate, Platform};

/// The text of the folder picker (TS `dialog.showOpenDialog` `title`).
pub const PICK_FOLDER_TITLE: &str = "Open a repository";

/// The answer when no terminal starts (TS `unavailable('No terminal program was found.')`).
pub const NO_TERMINAL: &str = "No terminal program was found.";

/// How often a started terminal is checked for its exit, so it is reaped (TS `child.unref()`;
/// Node reaped children itself).
const TERMINAL_REAP_POLL: Duration = Duration::from_secs(2);

/// What the window half of the bridge asks the foreground for.
#[derive(Debug)]
pub enum HostRequest {
    /// Show the folder picker and send back the chosen folder (`None`: cancelled).
    PickFolder(Sender<Option<String>>),
}

/// The terminals to try for a folder.
type Terminals = Box<dyn Fn(&str) -> Vec<Candidate> + Send + Sync>;

/// The desktop's [`WindowHost`]: the folders named on the command line, the folder picker and
/// the platform terminal.
pub struct DesktopHost {
    launch: Vec<String>,
    requests: Sender<HostRequest>,
    executor: BackgroundExecutor,
    terminals: Terminals,
}

impl std::fmt::Debug for DesktopHost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DesktopHost")
            .field("launch", &self.launch.len())
            .finish_non_exhaustive()
    }
}

impl DesktopHost {
    /// A host answering `launch_paths` with `launch` (absolute folders, see
    /// [`LaunchOptions::launch_dirs`](crate::LaunchOptions::launch_dirs)); started terminals are
    /// reaped on `executor`. Serve the returned receiver with [`serve_host_requests`].
    pub fn new(
        launch: Vec<String>,
        executor: BackgroundExecutor,
    ) -> (Arc<Self>, Receiver<HostRequest>) {
        let platform = Platform::current();
        let terminal_env = std::env::var("TERMINAL").ok();
        Self::with_terminals(
            launch,
            executor,
            Box::new(move |cwd| terminal::candidates(platform, cwd, terminal_env.as_deref())),
        )
    }

    /// [`new`](Self::new) with the terminals to try (tests never start a real terminal).
    fn with_terminals(
        launch: Vec<String>,
        executor: BackgroundExecutor,
        terminals: Terminals,
    ) -> (Arc<Self>, Receiver<HostRequest>) {
        let (requests, served) = async_channel::unbounded();
        let host = Self {
            launch,
            requests,
            executor,
            terminals,
        };
        (Arc::new(host), served)
    }
}

impl WindowHost for DesktopHost {
    fn launch_paths(&self) -> BoxFuture<'static, Vec<String>> {
        let paths = self.launch.clone();
        Box::pin(async move { paths })
    }

    fn pick_folder(&self) -> BoxFuture<'static, Option<String>> {
        let (answer, answered) = async_channel::bounded(1);
        let sent = self
            .requests
            .try_send(HostRequest::PickFolder(answer))
            .is_ok();
        Box::pin(async move {
            if !sent {
                return None;
            }
            answered.recv().await.ok().flatten()
        })
    }

    fn open_terminal(&self, path: String) -> BoxFuture<'static, BridgeResult<()>> {
        let tried = (self.terminals)(&path);
        let started = terminal::launch(&tried, Path::new(&path));
        let Some((mut child, program)) = started else {
            tracing::debug!("desktop.terminal.noneFound");
            return Box::pin(async { Err(unavailable(NO_TERMINAL)) });
        };
        tracing::debug!(program = %program, "desktop.terminal.opened");
        // Reap the terminal when it exits, without blocking a thread on it.
        let executor = self.executor.clone();
        self.executor
            .spawn(async move {
                while let Ok(None) = child.try_wait() {
                    executor.timer(TERMINAL_REAP_POLL).await;
                }
            })
            .detach();
        Box::pin(async { Ok(()) })
    }
}

/// Answers the host's requests on the foreground until every sender is gone: the folder picker
/// is `App::prompt_for_paths` for one directory (TS `properties: ['openDirectory']`).
pub fn serve_host_requests(requests: Receiver<HostRequest>, cx: &mut App) -> Task<()> {
    cx.spawn(async move |cx| {
        while let Ok(request) = requests.recv().await {
            match request {
                HostRequest::PickFolder(answer) => {
                    let prompt = cx.update(|cx| {
                        cx.prompt_for_paths(PathPromptOptions {
                            files: false,
                            directories: true,
                            multiple: false,
                            prompt: Some(PICK_FOLDER_TITLE.into()),
                        })
                    });
                    let picked = match prompt.await {
                        Ok(Ok(Some(paths))) => paths
                            .into_iter()
                            .next()
                            .map(|p| p.to_string_lossy().into_owned()),
                        Ok(Ok(None)) | Err(_) => None,
                        Ok(Err(e)) => {
                            // No portal or dialog on this desktop: treated as cancelled.
                            tracing::warn!(error = %e, "desktop.picker.failed");
                            None
                        }
                    };
                    // The asker may have gone (its future dropped); nothing to do then.
                    let _ = answer.try_send(picked);
                }
            }
        }
    })
}

#[cfg(test)]
mod tests;
