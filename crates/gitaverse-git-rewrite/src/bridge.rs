//! Bridges through which git calls back into prepared files instead of an interactive editor
//! (architecture.md §5 "Bridge"; port of `rewrite/bridge.ts`):
//!
//! - [`SequenceEditorBridge`] (`GIT_SEQUENCE_EDITOR`): replaces the todo git proposes with the
//!   rendered [`RebaseTodo`](gitaverse_ports::RebaseTodo);
//! - [`EditorBridge`] (`GIT_EDITOR`): when git asks for a commit message during the rebase
//!   (`reword`, the end of a squash group, `merge -c`), it looks up the commit git is processing
//!   (the last line of `rebase-merge/done`) and supplies the registered message; any other
//!   message is accepted unchanged.
//!
//! Both are one POSIX `sh` script under `<gitDir>/gitaverse/rebase-bridge/` (git runs editors
//! through its shell on every platform, Git for Windows included), with the todo, one
//! `msg-<oid>` file per message and the comment character chosen for the messages. The files
//! survive a stop so that a later `--continue` (another process) still supplies the messages;
//! they are removed when the rebase ends or is aborted. Nothing secret is written: the files
//! hold commit ids, todo lines and commit messages, all of which git stores anyway.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use gitaverse_domain::RepositoryInfo;
use gitaverse_git_write::internal::PathApi;
use gitaverse_kernel::{CallOptions, Result};
use gitaverse_ports::{FileSystemPort, Platform, RemoveOptions};

use crate::todo::RenderedRebaseTodo;

/// Environment for a git command that must never open an interactive editor (TS
/// `noEditorEnv`).
pub const NO_EDITOR_ENV: [(&str, &str); 2] = [("GIT_EDITOR", ":"), ("GIT_SEQUENCE_EDITOR", ":")];

/// [`NO_EDITOR_ENV`] as a map.
pub fn no_editor_env() -> BTreeMap<String, String> {
    NO_EDITOR_ENV
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect()
}

/// What a rebase command needs from the bridge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BridgeSession {
    /// `GIT_EDITOR` and `GIT_SEQUENCE_EDITOR` for the command.
    pub env: BTreeMap<String, String>,
    /// `core.commentChar` to pass (`-c`), when messages are supplied.
    pub comment_char: Option<char>,
}

impl BridgeSession {
    /// No editor at all, git's comment character.
    pub fn no_editor() -> Self {
        Self {
            env: no_editor_env(),
            comment_char: None,
        }
    }

    /// The environment as builder extras.
    pub(crate) fn env_pairs(&self) -> Vec<(&str, &str)> {
        self.env
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect()
    }
}

/// A single-quoted `sh` word.
pub fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// A native path as the git shell sees it (Git for Windows' sh accepts `C:/x/y`).
pub fn sh_path(path: &str, platform: Platform) -> String {
    if platform == Platform::Win32 {
        path.replace('\\', "/")
    } else {
        path.to_owned()
    }
}

const SCRIPT_NAME: &str = "editor.sh";
const TODO_NAME: &str = "todo";
const COMMENT_CHAR_NAME: &str = "comment-char";

/// Renders the `GIT_EDITOR` half of the bridge script and its environment value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditorBridge {
    script: String,
}

impl EditorBridge {
    /// `script`: the bridge script as the git shell sees its path.
    pub fn new(script: impl Into<String>) -> Self {
        Self {
            script: script.into(),
        }
    }

    /// The `msg` branch of the script: supplies `<bridge>/msg-<oid>` for the commit on the
    /// last replay line of `done` (`pick`/`reword`/`edit`/`squash`/`fixup`/`merge`, skipping
    /// `-C`/`-c`).
    pub fn script_section(&self, done_file: &str) -> String {
        [
            "msg)".to_owned(),
            format!("  done_file={}", sh_quote(done_file)),
            r#"  [ -f "$done_file" ] || exit 0"#.to_owned(),
            r"  oid=$(awk '$1 ~ /^(p|pick|r|reword|e|edit|s|squash|f|fixup|m|merge)$/ { last = $0 }"
                .to_owned(),
            r#"    END { n = split(last, f, /[ \t]+/); i = 2; if (f[i] == "-C" || f[i] == "-c") i = 3;"#
                .to_owned(),
            r#"    if (n >= i) print f[i] }' "$done_file")"#.to_owned(),
            r#"  case "$oid" in"#.to_owned(),
            r#"  "" | *[!0-9a-f]*) exit 0 ;;"#.to_owned(),
            "  esac".to_owned(),
            r#"  if [ -f "$bridge/msg-$oid" ]; then cat "$bridge/msg-$oid" > "$2" || exit 1; fi"#
                .to_owned(),
            "  exit 0 ;;".to_owned(),
        ]
        .join("\n")
    }

    /// `GIT_EDITOR`: the script in message mode.
    pub fn env_value(&self) -> String {
        format!("sh {} msg", sh_quote(&self.script))
    }
}

/// Prepares, resumes and removes the bridge files of a repository's rebase.
#[derive(Clone)]
pub struct SequenceEditorBridge {
    fs: Arc<dyn FileSystemPort>,
    platform: Platform,
    path: PathApi,
}

impl std::fmt::Debug for SequenceEditorBridge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SequenceEditorBridge")
            .field("platform", &self.platform)
            .finish_non_exhaustive()
    }
}

impl SequenceEditorBridge {
    /// A bridge writing through `fs` with the path rules of `platform` (no logger: failures
    /// are logged through `tracing`).
    pub fn new(fs: Arc<dyn FileSystemPort>, platform: Platform) -> Self {
        Self {
            fs,
            platform,
            path: PathApi::of(platform),
        }
    }

    /// `<gitDir>/gitaverse/rebase-bridge` (per worktree, like `rebase-merge/`).
    pub fn dir_of(&self, repo: &RepositoryInfo) -> String {
        self.path
            .join(&[repo.git_dir.as_str(), "gitaverse", "rebase-bridge"])
    }

    fn file(&self, repo: &RepositoryInfo, name: &str) -> String {
        self.path.join(&[&self.dir_of(repo), name])
    }

    /// The whole script (`seq` and `msg` modes).
    pub fn script(&self, repo: &RepositoryInfo) -> String {
        let bridge = sh_path(&self.dir_of(repo), self.platform);
        let done = sh_path(
            &self
                .path
                .join(&[repo.git_dir.as_str(), "rebase-merge", "done"]),
            self.platform,
        );
        [
            "#!/bin/sh".to_owned(),
            "# Generated by gitaverse (SequenceEditorBridge); removed when the rebase ends."
                .to_owned(),
            format!("bridge={}", sh_quote(&bridge)),
            r#"case "$1" in"#.to_owned(),
            "seq)".to_owned(),
            r#"  cat "$bridge/todo" > "$2" || exit 1"#.to_owned(),
            "  exit 0 ;;".to_owned(),
            EditorBridge::new(self.script_path(repo)).script_section(&done),
            "esac".to_owned(),
            "exit 0".to_owned(),
            String::new(),
        ]
        .join("\n")
    }

    fn script_path(&self, repo: &RepositoryInfo) -> String {
        sh_path(&self.file(repo, SCRIPT_NAME), self.platform)
    }

    fn session(&self, repo: &RepositoryInfo, comment_char: Option<char>) -> BridgeSession {
        let script = self.script_path(repo);
        BridgeSession {
            env: BTreeMap::from([
                (
                    "GIT_SEQUENCE_EDITOR".to_owned(),
                    format!("sh {} seq", sh_quote(&script)),
                ),
                (
                    "GIT_EDITOR".to_owned(),
                    EditorBridge::new(script).env_value(),
                ),
            ]),
            comment_char,
        }
    }

    /// Writes the todo, the messages and the script (replacing leftovers of an earlier rebase).
    ///
    /// # Errors
    ///
    /// The file system's error (`Io`) when a file cannot be written (nothing is left behind).
    pub async fn prepare(
        &self,
        repo: &RepositoryInfo,
        todo: &RenderedRebaseTodo,
        comment_char: Option<char>,
        opts: &CallOptions,
    ) -> Result<BridgeSession> {
        self.cleanup(repo).await;
        let dir = self.dir_of(repo);
        let mut files: Vec<(String, String)> = vec![
            (TODO_NAME.to_owned(), todo.text.clone()),
            (SCRIPT_NAME.to_owned(), self.script(repo)),
        ];
        if let Some(c) = comment_char {
            files.push((COMMENT_CHAR_NAME.to_owned(), c.to_string()));
        }
        for (oid, message) in &todo.messages {
            files.push((format!("msg-{oid}"), message.clone()));
        }
        self.fs.mkdirp(Path::new(&dir), opts).await?;
        for (name, content) in &files {
            let path = self.file(repo, name);
            if let Err(e) = self
                .fs
                .write_file_atomic(Path::new(&path), content.as_bytes(), opts)
                .await
            {
                self.cleanup(repo).await;
                return Err(e);
            }
        }
        Ok(self.session(repo, comment_char))
    }

    /// The session for continuing or skipping a rebase: the bridge's editor when its files
    /// exist (messages registered by `prepare` are still supplied), else no editor at all.
    ///
    /// # Errors
    ///
    /// None in practice (unreadable files read as absent); the `Result` keeps the TS shape.
    pub async fn resume(&self, repo: &RepositoryInfo, opts: &CallOptions) -> Result<BridgeSession> {
        let script = self.file(repo, SCRIPT_NAME);
        if !self.fs.exists(Path::new(&script), opts).await {
            return Ok(BridgeSession::no_editor());
        }
        let stored = self
            .fs
            .read_text(Path::new(&self.file(repo, COMMENT_CHAR_NAME)), opts)
            .await;
        let comment_char = stored.ok().and_then(|text| {
            let mut chars = text.chars();
            match (chars.next(), chars.next()) {
                (Some(c), None) => Some(c),
                _ => None,
            }
        });
        let mut session = self.session(repo, comment_char);
        // Continuing never edits the todo again.
        session
            .env
            .insert("GIT_SEQUENCE_EDITOR".to_owned(), ":".to_owned());
        Ok(session)
    }

    /// Removes the bridge files; never fails (a leftover is replaced by the next `prepare`).
    pub async fn cleanup(&self, repo: &RepositoryInfo) {
        let dir = self.dir_of(repo);
        let removed = self
            .fs
            .remove(
                Path::new(&dir),
                &RemoveOptions { recursive: true },
                &CallOptions::default(),
            )
            .await;
        if let Err(e) = removed {
            tracing::warn!(code = %e.code(), "rewrite.bridge.cleanupFailed");
        }
    }
}
