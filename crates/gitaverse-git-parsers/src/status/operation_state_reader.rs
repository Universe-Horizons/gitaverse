//! The in-progress operation of a worktree, from git's state files. Port of
//! `status/operation-state-reader.ts`.

use std::future::Future;
use std::path::Path;

use gitaverse_domain::{
    Oid, RefName, RepoPath, RepoRelativePath, RepositoryInfo, RepositoryOperationState,
};
use gitaverse_kernel::{CallOptions, ErrorCode, Result};

use crate::internal::errors::{Near, parse_error};
use crate::internal::values::{oid_value, ref_name_value};

const PARSER: &str = "operation state";

/// The kind of an existing file system entry, as far as the reader cares.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StateFileKind {
    /// A regular file.
    File,
    /// A directory.
    Directory,
    /// Anything else.
    Other,
}

/// The file system access the reader needs: the `read_text` and `stat` members of ports'
/// `FileSystemPort` (which this crate may not depend on; the engine adapts its port to this
/// trait). Paths are native absolute paths.
pub trait OperationStateFileSystem: Send + Sync {
    /// The text of a UTF-8 file.
    ///
    /// # Errors
    ///
    /// `NotFound` for a missing file; anything else (such as `Io`) is passed on by the reader.
    fn read_text<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> impl Future<Output = Result<String>> + Send + 'a;

    /// The kind of `path`, `None` when it does not exist.
    ///
    /// # Errors
    ///
    /// Any failure (`NotFound` is treated as absent by the reader).
    fn stat<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> impl Future<Output = Result<Option<StateFileKind>>> + Send + 'a;
}

impl<T: OperationStateFileSystem + ?Sized> OperationStateFileSystem for &T {
    fn read_text<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> impl Future<Output = Result<String>> + Send + 'a {
        (**self).read_text(path, opts)
    }

    fn stat<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> impl Future<Output = Result<Option<StateFileKind>>> + Send + 'a {
        (**self).stat(path, opts)
    }
}

impl<T: OperationStateFileSystem + ?Sized> OperationStateFileSystem for std::sync::Arc<T> {
    fn read_text<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> impl Future<Output = Result<String>> + Send + 'a {
        (**self).read_text(path, opts)
    }

    fn stat<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> impl Future<Output = Result<Option<StateFileKind>>> + Send + 'a {
        (**self).stat(path, opts)
    }
}

/// The state files the reader looks at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StateFile {
    RebaseMerge,
    RebaseMergeInteractive,
    RebaseMergeOnto,
    RebaseMergeHeadName,
    RebaseMergeMsgnum,
    RebaseMergeEnd,
    RebaseApply,
    RebaseApplyOnto,
    RebaseApplyHeadName,
    RebaseApplyNext,
    RebaseApplyLast,
    MergeHead,
    CherryPickHead,
    RevertHead,
    BisectStart,
}

impl StateFile {
    const fn name(self) -> &'static str {
        match self {
            Self::RebaseMerge => "rebase-merge",
            Self::RebaseMergeInteractive => "rebase-merge/interactive",
            Self::RebaseMergeOnto => "rebase-merge/onto",
            Self::RebaseMergeHeadName => "rebase-merge/head-name",
            Self::RebaseMergeMsgnum => "rebase-merge/msgnum",
            Self::RebaseMergeEnd => "rebase-merge/end",
            Self::RebaseApply => "rebase-apply",
            Self::RebaseApplyOnto => "rebase-apply/onto",
            Self::RebaseApplyHeadName => "rebase-apply/head-name",
            Self::RebaseApplyNext => "rebase-apply/next",
            Self::RebaseApplyLast => "rebase-apply/last",
            Self::MergeHead => "MERGE_HEAD",
            Self::CherryPickHead => "CHERRY_PICK_HEAD",
            Self::RevertHead => "REVERT_HEAD",
            Self::BisectStart => "BISECT_START",
        }
    }
}

/// Which rebase backend directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RebaseDir {
    Merge,
    Apply,
}

/// Derives the in-progress operation of a worktree from the state files git keeps in its git
/// directory (`RepositoryInfo::git_dir`, per worktree), as `git status` does.
///
/// Precedence when several are present: rebase (`rebase-merge/` = interactive or merge backend,
/// `rebase-apply/` = apply backend, also used by `git am`), then merge (`MERGE_HEAD`, every
/// line a head), cherry-pick (`CHERRY_PICK_HEAD`), revert (`REVERT_HEAD`), bisect
/// (`BISECT_START`). Rebase progress (`current`/`total`), `onto` and `head_name` are reported
/// when their files exist; `head_name` is omitted for a detached rebase.
///
/// Cancellation: `opts.cancel` is checked before every file access and `opts` is passed to the
/// file system; a cancelled token returns its reason (`Cancelled` or `Timeout`).
#[derive(Debug, Clone)]
pub struct OperationStateReader<F> {
    fs: F,
}

impl<F: OperationStateFileSystem> OperationStateReader<F> {
    /// A reader over `fs`.
    pub fn new(fs: F) -> Self {
        Self { fs }
    }

    /// The file system the reader uses.
    pub fn file_system(&self) -> &F {
        &self.fs
    }

    /// Reads the operation state of `repo`.
    ///
    /// # Errors
    ///
    /// `ParseError` when a state file has unexpected content; the file system's error (other
    /// than `NotFound`) such as `Io`; `Cancelled`/`Timeout` when `opts.cancel` fired.
    pub async fn read(
        &self,
        repo: &RepositoryInfo,
        opts: &CallOptions,
    ) -> Result<RepositoryOperationState> {
        if let Some(state) = self.rebase(repo, RebaseDir::Merge, opts).await? {
            return Ok(state);
        }
        if let Some(state) = self.rebase(repo, RebaseDir::Apply, opts).await? {
            return Ok(state);
        }
        if let Some(text) = self.text(repo, StateFile::MergeHead, opts).await? {
            let heads = text
                .split('\n')
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .map(|line| oid_value(PARSER, line, None))
                .collect::<Result<Vec<Oid>>>()?;
            return Ok(RepositoryOperationState::Merge { heads });
        }
        if let Some(head) = self.oid(repo, StateFile::CherryPickHead, opts).await? {
            return Ok(RepositoryOperationState::CherryPick { head });
        }
        if let Some(head) = self.oid(repo, StateFile::RevertHead, opts).await? {
            return Ok(RepositoryOperationState::Revert { head });
        }
        if self.exists(repo, StateFile::BisectStart, opts).await? {
            return Ok(RepositoryOperationState::Bisect);
        }
        Ok(RepositoryOperationState::None)
    }

    async fn rebase(
        &self,
        repo: &RepositoryInfo,
        dir: RebaseDir,
        opts: &CallOptions,
    ) -> Result<Option<RepositoryOperationState>> {
        let merge = dir == RebaseDir::Merge;
        let pick = |m: StateFile, a: StateFile| if merge { m } else { a };
        let present = self
            .exists(
                repo,
                pick(StateFile::RebaseMerge, StateFile::RebaseApply),
                opts,
            )
            .await?;
        if !present {
            return Ok(None);
        }
        let interactive = if merge {
            self.exists(repo, StateFile::RebaseMergeInteractive, opts)
                .await?
        } else {
            false
        };
        let onto = self
            .oid(
                repo,
                pick(StateFile::RebaseMergeOnto, StateFile::RebaseApplyOnto),
                opts,
            )
            .await?;
        let head_name = self
            .head_name(
                repo,
                pick(
                    StateFile::RebaseMergeHeadName,
                    StateFile::RebaseApplyHeadName,
                ),
                opts,
            )
            .await?;
        let current = self
            .number(
                repo,
                pick(StateFile::RebaseMergeMsgnum, StateFile::RebaseApplyNext),
                opts,
            )
            .await?;
        let total = self
            .number(
                repo,
                pick(StateFile::RebaseMergeEnd, StateFile::RebaseApplyLast),
                opts,
            )
            .await?;
        Ok(Some(RepositoryOperationState::Rebase {
            interactive,
            onto,
            head_name,
            current,
            total,
        }))
    }

    fn path(repo: &RepositoryInfo, file: StateFile) -> Result<RepoPath> {
        // Every state file name is a valid relative path; an Err would be a defect.
        let rel = RepoRelativePath::parse(file.name())?;
        Ok(repo.git_dir.join(&rel))
    }

    async fn exists(
        &self,
        repo: &RepositoryInfo,
        file: StateFile,
        opts: &CallOptions,
    ) -> Result<bool> {
        opts.cancel.check()?;
        let path = Self::path(repo, file)?;
        match self.fs.stat(Path::new(path.as_str()), opts).await {
            Ok(kind) => Ok(kind.is_some()),
            Err(e) if e.code() == ErrorCode::NotFound => Ok(false),
            Err(e) => Err(e),
        }
    }

    /// The file's text, or `None` when it does not exist.
    async fn text(
        &self,
        repo: &RepositoryInfo,
        file: StateFile,
        opts: &CallOptions,
    ) -> Result<Option<String>> {
        opts.cancel.check()?;
        let path = Self::path(repo, file)?;
        match self.fs.read_text(Path::new(path.as_str()), opts).await {
            Ok(text) => Ok(Some(text)),
            Err(e) if e.code() == ErrorCode::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    async fn oid(
        &self,
        repo: &RepositoryInfo,
        file: StateFile,
        opts: &CallOptions,
    ) -> Result<Option<Oid>> {
        let Some(text) = self.text(repo, file, opts).await? else {
            return Ok(None);
        };
        // CHERRY_PICK_HEAD and friends hold one id and a newline.
        let first = text.split('\n').next().unwrap_or("").trim();
        oid_value(PARSER, first, None).map(Some)
    }

    async fn head_name(
        &self,
        repo: &RepositoryInfo,
        file: StateFile,
        opts: &CallOptions,
    ) -> Result<Option<RefName>> {
        let Some(text) = self.text(repo, file, opts).await? else {
            return Ok(None);
        };
        let name = text.trim();
        if name.is_empty() || name == "detached HEAD" {
            return Ok(None);
        }
        ref_name_value(PARSER, name, None).map(Some)
    }

    async fn number(
        &self,
        repo: &RepositoryInfo,
        file: StateFile,
        opts: &CallOptions,
    ) -> Result<Option<u32>> {
        let Some(text) = self.text(repo, file, opts).await? else {
            return Ok(None);
        };
        let text = text.trim();
        let parsed = ((1..=9).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_digit()))
            .then(|| text.parse::<u32>().ok())
            .flatten();
        match parsed {
            Some(n) => Ok(Some(n)),
            None => Err(parse_error(
                PARSER,
                "state file is not a number",
                None,
                Some(Near::Text(text)),
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::{Arc, Mutex};

    use gitaverse_domain::{ObjectFormat, RepoId};
    use gitaverse_kernel::{AppError, CancellationToken, Message};

    use super::*;
    use crate::test_util::assert_empty;
    use crate::test_util::{OID_A, OID_B, OID_C, oid};

    type OnCall = Box<dyn Fn(usize) + Send + Sync>;

    /// A minimal in-memory file system: files map to text, directories to `None`.
    #[derive(Default)]
    struct FakeFs {
        root: String,
        entries: Mutex<BTreeMap<String, Option<String>>>,
        calls: Mutex<Vec<String>>,
        fail_on: Option<(String, AppError)>,
        on_call: Option<OnCall>,
    }

    impl FakeFs {
        fn new(root: &str) -> Self {
            Self {
                root: root.to_owned(),
                ..Self::default()
            }
        }

        fn file(self, rel: &str, text: &str) -> Self {
            self.set(&format!("{}/{rel}", self.root), Some(text));
            self
        }

        fn dir(self, rel: &str) -> Self {
            self.set(&format!("{}/{rel}", self.root), None);
            self
        }

        fn set(&self, path: &str, value: Option<&str>) {
            self.entries
                .lock()
                .unwrap()
                .insert(path.to_owned(), value.map(str::to_owned));
        }

        fn calls(&self) -> Vec<String> {
            self.calls.lock().unwrap().clone()
        }

        fn record(&self, path: &Path) -> (String, Option<AppError>) {
            let p = path.to_str().unwrap().to_owned();
            let n = {
                let mut calls = self.calls.lock().unwrap();
                calls.push(p.clone());
                calls.len()
            };
            if let Some(f) = &self.on_call {
                f(n);
            }
            let failure = self
                .fail_on
                .as_ref()
                .filter(|(fp, _)| *fp == p)
                .map(|(_, e)| e.clone());
            (p, failure)
        }
    }

    impl OperationStateFileSystem for FakeFs {
        fn read_text<'a>(
            &'a self,
            path: &'a Path,
            _opts: &'a CallOptions,
        ) -> impl Future<Output = Result<String>> + Send + 'a {
            let (p, failure) = self.record(path);
            let result = match failure {
                Some(e) => Err(e),
                None => match self.entries.lock().unwrap().get(&p) {
                    Some(Some(text)) => Ok(text.clone()),
                    _ => Err(AppError::new(
                        ErrorCode::NotFound,
                        Message::new("test.notFound", "not found"),
                    )
                    .with_path(&p)),
                },
            };
            std::future::ready(result)
        }

        fn stat<'a>(
            &'a self,
            path: &'a Path,
            _opts: &'a CallOptions,
        ) -> impl Future<Output = Result<Option<StateFileKind>>> + Send + 'a {
            let (p, failure) = self.record(path);
            let result = match failure {
                Some(e) => Err(e),
                None => Ok(self.entries.lock().unwrap().get(&p).map(|v| match v {
                    None => StateFileKind::Directory,
                    Some(_) => StateFileKind::File,
                })),
            };
            std::future::ready(result)
        }
    }

    const GIT_DIR: &str = "/repo/.git";

    fn repo() -> RepositoryInfo {
        RepositoryInfo {
            id: RepoId::parse("repo").unwrap(),
            worktree: Some(RepoPath::parse("/repo").unwrap()),
            git_dir: RepoPath::parse(GIT_DIR).unwrap(),
            common_dir: RepoPath::parse(GIT_DIR).unwrap(),
            is_bare: false,
            is_shallow: false,
            object_format: ObjectFormat::Sha1,
        }
    }

    fn io() -> AppError {
        AppError::new(ErrorCode::Io, Message::new("test.io", "io"))
    }

    fn read_with(fs: &FakeFs, opts: &CallOptions) -> Result<RepositoryOperationState> {
        smol::block_on(OperationStateReader::new(fs).read(&repo(), opts))
    }

    fn read(fs: &FakeFs) -> Result<RepositoryOperationState> {
        read_with(fs, &CallOptions::default())
    }

    fn rebase(
        interactive: bool,
        onto: Option<&str>,
        head_name: Option<&str>,
        current: Option<u32>,
        total: Option<u32>,
    ) -> RepositoryOperationState {
        RepositoryOperationState::Rebase {
            interactive,
            onto: onto.map(oid),
            head_name: head_name.map(|n| RefName::parse(n).unwrap()),
            current,
            total,
        }
    }

    #[test]
    fn reports_none_when_no_state_file_exists() {
        assert_eq!(
            read(&FakeFs::new(GIT_DIR)),
            Ok(RepositoryOperationState::None)
        );
    }

    #[test]
    fn reads_a_merge_with_one_or_several_heads() {
        assert_eq!(
            read(&FakeFs::new(GIT_DIR).file("MERGE_HEAD", &format!("{OID_A}\n"))),
            Ok(RepositoryOperationState::Merge {
                heads: vec![oid(OID_A)]
            })
        );
        assert_eq!(
            read(
                &FakeFs::new(GIT_DIR)
                    .file("MERGE_HEAD", &format!("{OID_A}\n{OID_B}\r\n\n{OID_C}\n"))
            ),
            Ok(RepositoryOperationState::Merge {
                heads: vec![oid(OID_A), oid(OID_B), oid(OID_C)]
            })
        );
    }

    #[test]
    fn reads_an_interactive_rebase_with_progress_rebase_merge() {
        let fs = FakeFs::new(GIT_DIR)
            .dir("rebase-merge")
            .file("rebase-merge/interactive", "")
            .file("rebase-merge/onto", &format!("{OID_A}\n"))
            .file("rebase-merge/head-name", "refs/heads/feature\n")
            .file("rebase-merge/msgnum", "2\n")
            .file("rebase-merge/end", "5\n");
        assert_eq!(
            read(&fs),
            Ok(rebase(
                true,
                Some(OID_A),
                Some("refs/heads/feature"),
                Some(2),
                Some(5)
            ))
        );
    }

    #[test]
    fn reads_a_non_interactive_merge_backend_rebase_without_optional_files() {
        assert_eq!(
            read(&FakeFs::new(GIT_DIR).dir("rebase-merge")),
            Ok(rebase(false, None, None, None, None))
        );
    }

    #[test]
    fn omits_head_name_for_a_detached_rebase() {
        let fs = FakeFs::new(GIT_DIR)
            .dir("rebase-merge")
            .file("rebase-merge/head-name", "detached HEAD\n");
        assert_eq!(read(&fs), Ok(rebase(false, None, None, None, None)));
        let empty = FakeFs::new(GIT_DIR)
            .dir("rebase-apply")
            .file("rebase-apply/head-name", "\n");
        assert_eq!(read(&empty), Ok(rebase(false, None, None, None, None)));
    }

    #[test]
    fn prefers_rebase_merge_when_both_rebase_directories_exist() {
        let fs = FakeFs::new(GIT_DIR)
            .dir("rebase-merge")
            .file("rebase-merge/msgnum", "2")
            .dir("rebase-apply")
            .file("rebase-apply/next", "7");
        assert_eq!(read(&fs), Ok(rebase(false, None, None, Some(2), None)));
    }

    #[test]
    fn reads_an_apply_backend_rebase_or_am_rebase_apply() {
        let fs = FakeFs::new(GIT_DIR)
            .dir("rebase-apply")
            .file("rebase-apply/onto", OID_B)
            .file("rebase-apply/head-name", "refs/heads/topic")
            .file("rebase-apply/next", "1")
            .file("rebase-apply/last", "3");
        assert_eq!(
            read(&fs),
            Ok(rebase(
                false,
                Some(OID_B),
                Some("refs/heads/topic"),
                Some(1),
                Some(3)
            ))
        );
    }

    #[test]
    fn reads_cherry_pick_revert_and_bisect() {
        assert_eq!(
            read(&FakeFs::new(GIT_DIR).file("CHERRY_PICK_HEAD", &format!("{OID_A}\n"))),
            Ok(RepositoryOperationState::CherryPick { head: oid(OID_A) })
        );
        assert_eq!(
            read(&FakeFs::new(GIT_DIR).file("REVERT_HEAD", &format!("{OID_B}\n"))),
            Ok(RepositoryOperationState::Revert { head: oid(OID_B) })
        );
        assert_eq!(
            read(&FakeFs::new(GIT_DIR).file("BISECT_START", "main\n")),
            Ok(RepositoryOperationState::Bisect)
        );
    }

    #[test]
    fn applies_the_precedence_rebase_merge_cherry_pick_revert_bisect() {
        let all = FakeFs::new(GIT_DIR)
            .file("MERGE_HEAD", OID_A)
            .file("CHERRY_PICK_HEAD", OID_B)
            .file("REVERT_HEAD", OID_C)
            .file("BISECT_START", "x");
        let opts = CallOptions::default();
        assert_eq!(
            read_with(&all, &opts),
            Ok(RepositoryOperationState::Merge {
                heads: vec![oid(OID_A)]
            })
        );
        let all = all.dir("rebase-apply");
        assert_eq!(
            read_with(&all, &opts),
            Ok(rebase(false, None, None, None, None))
        );
        let all = all.dir("rebase-merge");
        assert_eq!(
            read_with(&all, &opts),
            Ok(rebase(false, None, None, None, None))
        );
        let no_merge = FakeFs::new(GIT_DIR)
            .file("CHERRY_PICK_HEAD", OID_B)
            .file("REVERT_HEAD", OID_C);
        assert_eq!(
            read(&no_merge),
            Ok(RepositoryOperationState::CherryPick { head: oid(OID_B) })
        );
    }

    #[test]
    fn uses_the_per_worktree_git_directory_with_the_native_separator() {
        let mut win_repo = repo();
        win_repo.git_dir = RepoPath::parse("C:\\repo\\.git\\worktrees\\wt").unwrap();
        let fs = FakeFs::new("C:\\repo\\.git\\worktrees\\wt");
        fs.set("C:\\repo\\.git\\worktrees\\wt\\MERGE_HEAD", Some(OID_A));
        let r =
            smol::block_on(OperationStateReader::new(&fs).read(&win_repo, &CallOptions::default()));
        assert_eq!(
            r,
            Ok(RepositoryOperationState::Merge {
                heads: vec![oid(OID_A)]
            })
        );
        assert!(
            fs.calls()
                .contains(&"C:\\repo\\.git\\worktrees\\wt\\rebase-merge".to_owned())
        );
    }

    #[test]
    fn rejects_malformed_head_files() {
        for (file, text) in [
            ("MERGE_HEAD", "not-an-oid"),
            ("CHERRY_PICK_HEAD", "zz"),
            ("REVERT_HEAD", ""),
        ] {
            let r = read(&FakeFs::new(GIT_DIR).file(file, text));
            assert_eq!(r.unwrap_err().code(), ErrorCode::ParseError, "{file}");
        }
    }

    #[test]
    fn rejects_a_malformed_rebase_file() {
        for (file, text) in [
            ("rebase-merge/onto", "zz"),
            ("rebase-merge/head-name", "bad..name"),
            ("rebase-merge/msgnum", "two"),
            ("rebase-merge/msgnum", "+2"),
            ("rebase-merge/end", "-1"),
        ] {
            let r = read(&FakeFs::new(GIT_DIR).dir("rebase-merge").file(file, text));
            assert_eq!(r.unwrap_err().code(), ErrorCode::ParseError, "{file}");
        }
    }

    #[test]
    fn propagates_a_file_system_error() {
        for file in [
            "rebase-merge",
            "rebase-merge/interactive",
            "rebase-merge/onto",
            "rebase-merge/head-name",
            "rebase-merge/msgnum",
            "rebase-merge/end",
            "rebase-apply",
            "MERGE_HEAD",
            "CHERRY_PICK_HEAD",
            "REVERT_HEAD",
            "BISECT_START",
        ] {
            let mut fs = if file.starts_with("rebase-merge") {
                FakeFs::new(GIT_DIR).dir("rebase-merge")
            } else {
                FakeFs::new(GIT_DIR)
            };
            fs.fail_on = Some((format!("{GIT_DIR}/{file}"), io()));
            assert_eq!(read(&fs), Err(io()), "{file}");
        }
    }

    #[test]
    fn treats_not_found_from_stat_as_absent() {
        let mut fs = FakeFs::new(GIT_DIR);
        fs.fail_on = Some((
            format!("{GIT_DIR}/rebase-merge"),
            AppError::new(ErrorCode::NotFound, Message::new("k", "f")),
        ));
        assert_eq!(read(&fs), Ok(RepositoryOperationState::None));
    }

    #[test]
    fn returns_cancelled_when_the_signal_is_already_aborted_and_touches_no_file() {
        let fs = FakeFs::new(GIT_DIR);
        let token = CancellationToken::new();
        token.cancel();
        let r = read_with(&fs, &CallOptions::with_cancel(token));
        assert_eq!(r.unwrap_err().code(), ErrorCode::Cancelled);
        assert_empty(&fs.calls());
    }

    #[test]
    fn stops_at_the_next_file_access_when_aborted_mid_way() {
        let token = CancellationToken::new();
        let mut fs = FakeFs::new(GIT_DIR).file("MERGE_HEAD", OID_A);
        let cancel = Arc::new(token.clone());
        fs.on_call = Some(Box::new(move |n| {
            if n == 2 {
                cancel.cancel();
            }
        }));
        let r = read_with(&fs, &CallOptions::with_cancel(token));
        assert_eq!(r.unwrap_err().code(), ErrorCode::Cancelled);
        assert_eq!(fs.calls().len(), 2);
    }

    #[test]
    fn the_read_future_is_send() {
        fn assert_send<T: Send>(_: &T) {}
        let fs = FakeFs::new(GIT_DIR);
        let reader = OperationStateReader::new(&fs);
        let r = repo();
        let opts = CallOptions::default();
        let fut = reader.read(&r, &opts);
        assert_send(&fut);
        drop(fut);
    }
}
