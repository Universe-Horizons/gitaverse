//! The window half of the bridge (TS `electron/main.ts` `launchPaths`, `pickFolder` and
//! `openTerminal`, and the Rust addition `pick_file`): a [`WindowHost`] for
//! `gitaverse_ui_repo::RepoBridge`.
//!
//! The bridge calls it from any thread (the store's futures run on GPUI's background executor),
//! but the folder and file pickers are platform dialogs that only the foreground may open. So
//! [`DesktopHost::pick_folder`] and [`DesktopHost::pick_file`] send a [`HostRequest`] over a
//! channel, and [`serve_host_requests`] answers it on the foreground with
//! `App::prompt_for_paths`, or, for a file on Linux, the file chooser portal directly so that it
//! opens in the right folder (GPUI's `PathPromptOptions` has no start folder).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use async_channel::{Receiver, Sender};
use gitaverse_kernel::BoxFuture;
use gitaverse_ui_model::{BridgeResult, FilePickRequest};
use gitaverse_ui_repo::{WindowHost, unavailable};
use gpui::{App, AsyncApp, BackgroundExecutor, PathPromptOptions, Task};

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
    /// Show the file picker for one file and send back the chosen file (`Ok(None)`: cancelled;
    /// `Err`: no picker can open).
    PickFile {
        /// Its title, accept button and start folder.
        request: FilePickRequest,
        /// Where the answer goes.
        answer: Sender<BridgeResult<Option<String>>>,
    },
}

/// How the file picker is opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FilePicker {
    /// GPUI's `prompt_for_paths` (files only, one file). It cannot set a start folder: this is
    /// what macOS and Windows use, and the Linux fallback. Chosen directly only by tests.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "the window serves the platform picker; tests use GPUI's"
        )
    )]
    Gpui,
    /// The platform's own picker where it can start in a folder: the file chooser portal on
    /// Linux (falling back to [`Gpui`](Self::Gpui) when the portal fails), GPUI elsewhere.
    Platform,
}

/// The folder the file picker starts in: the folder of `near` (after `~/` expansion) when it
/// is a directory, else `<home>/.ssh` when it is one, else the home folder.
#[cfg_attr(
    not(any(test, target_os = "linux")),
    expect(dead_code, reason = "only the Linux portal can start in a folder")
)]
pub(crate) fn pick_start_dir(near: Option<&str>, home: Option<&Path>) -> Option<PathBuf> {
    let near =
        near.map(str::trim)
            .filter(|n| !n.is_empty())
            .map(|n| match (n.strip_prefix("~/"), home) {
                (Some(rest), Some(home)) => home.join(rest),
                _ => PathBuf::from(n),
            });
    if let Some(dir) = near.as_deref().and_then(Path::parent)
        && dir.is_absolute()
        && dir.is_dir()
    {
        return Some(dir.to_path_buf());
    }
    let home = home?;
    let ssh = home.join(".ssh");
    Some(if ssh.is_dir() {
        ssh
    } else {
        home.to_path_buf()
    })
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

    fn pick_file(
        &self,
        request: FilePickRequest,
    ) -> BoxFuture<'static, BridgeResult<Option<String>>> {
        let (answer, answered) = async_channel::bounded(1);
        let sent = self
            .requests
            .try_send(HostRequest::PickFile { request, answer })
            .is_ok();
        Box::pin(async move {
            if !sent {
                return Ok(None);
            }
            answered.recv().await.unwrap_or(Ok(None))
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
/// is `App::prompt_for_paths` for one directory (TS `properties: ['openDirectory']`), the file
/// picker the platform's ([`FilePicker::Platform`]).
pub fn serve_host_requests(requests: Receiver<HostRequest>, cx: &mut App) -> Task<()> {
    serve_host_requests_with(requests, FilePicker::Platform, cx)
}

/// [`serve_host_requests`] with the file picker to use (tests use [`FilePicker::Gpui`], whose
/// prompts the test platform answers).
pub(crate) fn serve_host_requests_with(
    requests: Receiver<HostRequest>,
    picker: FilePicker,
    cx: &mut App,
) -> Task<()> {
    cx.spawn(async move |cx| {
        while let Ok(request) = requests.recv().await {
            match request {
                HostRequest::PickFile { request, answer } => {
                    let picked = pick_file(&request, picker, cx).await;
                    if let Err(e) = &picked {
                        tracing::warn!(code = e.code.as_str(), "desktop.filePicker.failed");
                    }
                    // The asker may have gone (its future dropped); nothing to do then.
                    let _ = answer.try_send(picked);
                }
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

/// Opens the file picker for `request` and answers the chosen file.
async fn pick_file(
    request: &FilePickRequest,
    picker: FilePicker,
    cx: &mut AsyncApp,
) -> BridgeResult<Option<String>> {
    #[cfg(target_os = "linux")]
    if picker == FilePicker::Platform {
        let home = std::env::home_dir();
        let start = pick_start_dir(request.near.as_deref(), home.as_deref());
        match portal::pick_file(request, start).await {
            Ok(picked) => return Ok(picked.map(|p| p.to_string_lossy().into_owned())),
            // No portal, or it failed: GPUI's picker (in its own folder) still may open.
            Err(e) => tracing::debug!(error = %e, "desktop.filePicker.portalFailed"),
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = picker;
    let prompt = cx.update(|cx| {
        cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(request.accept.clone().into()),
        })
    });
    match prompt.await {
        Ok(Ok(Some(paths))) => Ok(paths
            .into_iter()
            .next()
            .map(|p| p.to_string_lossy().into_owned())),
        Ok(Ok(None)) | Err(_) => Ok(None),
        Ok(Err(e)) => Err(unavailable(e.to_string())),
    }
}

/// The file chooser portal (`org.freedesktop.portal.FileChooser`) asked directly, so the picker
/// opens in a given folder: GPUI's `PathPromptOptions` has no start folder, and `~/.ssh` is a
/// hidden folder the picker would not show on its own. Works in the Flatpak too. The dialog is
/// not tied to the window (no window identifier yet).
#[cfg(target_os = "linux")]
mod portal {
    use std::path::PathBuf;

    use ashpd::desktop::ResponseError;
    use ashpd::desktop::file_chooser::{FileFilter, SelectedFiles};
    use gitaverse_ui_model::{FilePickFilter, FilePickRequest};

    /// The portal's filter of `f`.
    pub(super) fn file_filter(f: &FilePickFilter) -> FileFilter {
        f.patterns
            .iter()
            .fold(FileFilter::new(&f.name), |filter, p| filter.glob(p))
    }

    /// One file for `request`, starting in `start`, its first filter chosen; `Ok(None)` when
    /// cancelled.
    pub(super) async fn pick_file(
        request: &FilePickRequest,
        start: Option<PathBuf>,
    ) -> Result<Option<PathBuf>, ashpd::Error> {
        let filters: Vec<FileFilter> = request.filters.iter().map(file_filter).collect();
        let request = SelectedFiles::open_file()
            .title(request.title.as_str())
            .accept_label(request.accept.as_str())
            .modal(true)
            .multiple(false)
            .directory(false)
            .current_filter(filters.first().cloned())
            .filters(filters)
            .current_folder::<PathBuf>(start)?
            .send()
            .await?;
        match request.response() {
            Ok(files) => Ok(files.uris().iter().find_map(|u| file_path(u.as_str()))),
            Err(ashpd::Error::Response(ResponseError::Cancelled)) => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// The local path of a `file://` URI (percent-decoded); `None` for anything else.
    pub(super) fn file_path(uri: &str) -> Option<PathBuf> {
        use std::os::unix::ffi::OsStringExt as _;
        let rest = uri.strip_prefix("file://")?;
        let path = rest.strip_prefix("localhost").unwrap_or(rest);
        if !path.starts_with('/') {
            return None;
        }
        let bytes = path.as_bytes();
        let mut out = Vec::with_capacity(bytes.len());
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'%' {
                let hex = std::str::from_utf8(bytes.get(i + 1..i + 3)?).ok()?;
                out.push(u8::from_str_radix(hex, 16).ok()?);
                i += 3;
            } else {
                out.push(bytes[i]);
                i += 1;
            }
        }
        Some(PathBuf::from(std::ffi::OsString::from_vec(out)))
    }
}

#[cfg(test)]
mod tests;
