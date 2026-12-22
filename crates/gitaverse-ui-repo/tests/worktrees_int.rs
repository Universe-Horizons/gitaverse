//! The worktrees of real repositories through the store, the real core and real git (F-066):
//! the list and its counts, adding, removing without losing anything that was not named,
//! cleaning up, worktrees that a terminal adds and removes, and two tabs of one repository.

#![allow(
    clippy::assert_is_empty,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "real-git integration tests: assertions, folders on disk"
)]

mod support;

use std::future::Future;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use gitaverse_adapter_os::{OsFileSystem, SystemClock};
use gitaverse_git_fixtures::IsolatedGitEnv;
use gitaverse_ui_model::{
    AppState, AppStore, CheckoutPolicy, GitBridge, Modal, RemoveStage, StoreDeps, Worktree,
    WorktreeField,
};
use gitaverse_ui_repo::{NoWindow, RepoBridge};
use support::{eventually, o, ok, parts, run};

fn text(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

/// A repository `shop` with `feature/login`, its folder's real path, and a window on it.
struct Shop {
    iso: IsolatedGitEnv,
    /// The folder the repository and its worktrees are in.
    code: PathBuf,
    main: PathBuf,
}

impl Shop {
    fn new() -> Self {
        let iso = IsolatedGitEnv::new();
        let code = iso.home().join("code");
        std::fs::create_dir_all(code.join("shop")).unwrap();
        let code = std::fs::canonicalize(code).unwrap();
        let s = Self {
            main: code.join("shop"),
            code,
            iso,
        };
        s.git(&["init", "-q", "-b", "main"]);
        std::fs::write(s.main.join(".gitignore"), ".env\ntarget/\n").unwrap();
        std::fs::write(s.main.join("cart.txt"), "one\n").unwrap();
        s.git(&["add", "."]);
        s.git(&["commit", "-qm", "First"]);
        s.git(&["branch", "feature/login"]);
        s
    }

    fn git_in(&self, dir: &Path, args: &[&str]) -> String {
        self.iso.run_ok(dir, args).stdout_text().trim().to_owned()
    }

    fn git(&self, args: &[&str]) -> String {
        self.git_in(&self.main, args)
    }

    fn at(&self, name: &str) -> PathBuf {
        self.code.join(name)
    }

    /// `git worktree add`, as a terminal or an agent does it: on `branch`, or detached.
    fn add(&self, name: &str, branch: Option<&str>) -> PathBuf {
        let path = self.at(name);
        let folder = text(&path);
        match branch {
            Some(b) => self.git(&["worktree", "add", "-q", &folder, b]),
            None => self.git(&["worktree", "add", "-q", "--detach", &folder]),
        };
        path
    }

    fn commit_in(&self, dir: &Path, file: &str) {
        std::fs::write(dir.join(file), "x\n").unwrap();
        self.git_in(dir, &["add", file]);
        self.git_in(dir, &["commit", "-qm", file]);
    }

    fn branch_exists(&self, name: &str) -> bool {
        !self.git(&["branch", "--list", name]).is_empty()
    }
}

/// The store of a window over the real core.
struct Window {
    store: Arc<AppStore>,
    bridge: RepoBridge,
}

impl Window {
    fn st(&self) -> Arc<AppState> {
        self.store.state()
    }

    async fn until(&self, what: impl Fn(&AppState) -> bool) {
        eventually(|| {
            let holds = what(&self.st());
            async move { holds }
        })
        .await;
    }

    async fn open(&self, path: &Path) {
        assert!(
            self.store.open_repository(text(path)).await,
            "{:?}",
            self.st().toasts
        );
        self.until(|s| s.active_worktrees().is_some()).await;
    }

    fn row(&self, path: &Path) -> Option<Worktree> {
        self.st().active_worktrees()?.at(&text(path)).cloned()
    }

    fn names(&self) -> Vec<String> {
        self.st()
            .active_worktrees()
            .map(|w| w.list.iter().map(|w| w.name().to_owned()).collect())
            .unwrap_or_default()
    }

    fn tabs(&self) -> Vec<String> {
        self.st().tabs.iter().map(|t| t.name.clone()).collect()
    }

    /// Asks to remove `path` and waits until the question can be answered.
    async fn ask(&self, path: &Path) {
        self.store.ask_remove_worktree(&text(path));
        self.answerable().await;
    }

    async fn answerable(&self) {
        self.until(|s| {
            s.remove_worktree
                .as_ref()
                .is_some_and(|q| !matches!(q.stage, RemoveStage::Reading | RemoveStage::Removing))
        })
        .await;
    }

    fn lost(&self) -> Vec<String> {
        self.st().remove_worktree.as_ref().unwrap().lost()
    }

    /// Answers yes and waits for the end.
    async fn remove(&self) {
        self.store.confirm_remove_worktree();
        self.until(|s| s.modal.is_none() && s.op.is_none()).await;
    }

    async fn undo(&self) {
        self.store.undo();
        self.until(|s| s.op.is_none()).await;
    }
}

fn with_window<F, Fut>(test: F)
where
    F: FnOnce(Rc<Shop>, Window) -> Fut,
    Fut: Future<Output = ()>,
{
    with_shop(Shop::new(), test);
}

fn with_shop<F, Fut>(shop: Shop, test: F)
where
    F: FnOnce(Rc<Shop>, Window) -> Fut,
    Fut: Future<Output = ()>,
{
    // Shared, so that the environment outlives a test that uses only a part of it.
    let shop = Rc::new(shop);
    run(|spawn| async move {
        let rc = gitaverse_host::test_support::boot_real_core(
            parts(&shop.iso),
            Arc::clone(&spawn),
            |_| {},
        )
        .await;
        let bridge = RepoBridge::for_core(&rc.core, Arc::new(NoWindow));
        bridge.set_worktree_files(Arc::new(OsFileSystem::new()));
        let store = AppStore::new(StoreDeps {
            clock: Arc::new(SystemClock::new()),
            bridge: Some(Arc::new(bridge.clone()) as Arc<dyn GitBridge>),
            spawn: Arc::clone(&spawn),
        });
        test(
            Rc::clone(&shop),
            Window {
                store: Arc::clone(&store),
                bridge,
            },
        )
        .await;
        store.dispose();
        rc.core.dispose().await;
    });
}

// ---------------------------------------------------------------------- the list

#[test]
fn the_list_knows_every_kind_of_worktree() {
    let shop = Shop::new();
    let login = shop.add("shop-login", Some("feature/login"));
    let detached = shop.add("at a commit", None);
    let locked = shop.add("locked", None);
    let away = shop.add("away", None);
    let gone = shop.add("gone", None);
    shop.git(&[
        "worktree",
        "lock",
        "--reason",
        "on a USB disk",
        &text(&locked),
    ]);
    shop.git(&["worktree", "lock", &text(&away)]);
    std::fs::remove_dir_all(&away).unwrap();
    std::fs::remove_dir_all(&gone).unwrap();
    std::fs::write(login.join("cart.txt"), "two\n").unwrap();
    std::fs::write(login.join("new.txt"), "new\n").unwrap();
    with_shop(shop, |shop, w| async move {
        w.open(&shop.main).await;
        assert_eq!(
            w.names(),
            [
                "shop",
                "at a commit",
                "away",
                "gone",
                "locked",
                "shop-login"
            ]
        );
        let main = w.row(&shop.main).unwrap();
        assert!(main.is_main && main.is_current && !main.is_bare);
        assert_eq!(main.branch.as_deref(), Some("main"));
        let row = w.row(&login).unwrap();
        assert!(!row.is_main && !row.is_current && !row.locked);
        assert_eq!(row.branch.as_deref(), Some("feature/login"));
        let row = w.row(&detached).unwrap();
        assert_eq!(row.branch, None);
        assert_eq!(row.place(), shop.git(&["rev-parse", "--short=7", "HEAD"]));
        let row = w.row(&locked).unwrap();
        assert!(row.locked && row.missing.is_none());
        assert_eq!(row.lock_reason.as_deref(), Some("on a USB disk"));
        // git doesn't call a locked one missing.
        let row = w.row(&away).unwrap();
        assert!(row.locked && row.missing.is_some());
        assert!(w.row(&gone).unwrap().missing.is_some());

        w.until(|s| {
            let rows = s.active_worktrees().unwrap();
            rows.at(&text(&login)).unwrap().changes == Some(2)
                && rows.at(&text(&detached)).unwrap().changes == Some(0)
                && rows.at(&text(&locked)).unwrap().changes == Some(0)
        })
        .await;
        assert_eq!(w.row(&gone).unwrap().changes, None);
    });
}

#[test]
fn a_bare_main_folder_is_listed_and_named_after_its_project() {
    let shop = Shop::new();
    let bare = shop.at("store.git");
    shop.git(&["clone", "-q", "--bare", ".", &text(&bare)]);
    let main = shop.at("store-main");
    shop.git_in(&bare, &["worktree", "add", "-q", &text(&main), "main"]);
    with_shop(shop, |shop, w| async move {
        w.open(&main).await;
        assert_eq!(w.names(), ["store.git", "store-main"]);
        let row = w.row(&bare).unwrap();
        assert!(row.is_main && row.is_bare && !row.is_current);
        assert!(w.row(&main).unwrap().is_current);
        w.store.open_new_worktree();
        w.store.set_worktree_name("fix");
        let suggested = text(&shop.at("store-fix"));
        w.until(|s| s.new_worktree.as_ref().unwrap().folder == suggested)
            .await;
    });
}

#[test]
fn a_worktree_that_a_terminal_adds_and_removes_is_seen_from_every_folder() {
    let shop = Shop::new();
    let login = shop.add("shop-login", Some("feature/login"));
    with_shop(shop, |shop, w| async move {
        for seen_from in [&shop.main, &login] {
            w.open(seen_from).await;
            let before = w.names();
            let new = shop.add("terminal", None);
            w.until(|s| {
                s.active_worktrees()
                    .is_some_and(|l| l.at(&text(&new)).is_some())
            })
            .await;
            shop.git(&["worktree", "lock", &text(&new)]);
            w.until(|s| {
                s.active_worktrees()
                    .unwrap()
                    .at(&text(&new))
                    .unwrap()
                    .locked
            })
            .await;
            shop.git(&["worktree", "unlock", &text(&new)]);
            shop.git(&["worktree", "remove", &text(&new)]);
            w.until(|s| {
                s.active_worktrees()
                    .is_some_and(|l| l.at(&text(&new)).is_none())
            })
            .await;
            assert_eq!(w.names(), before);
        }
    });
}

#[test]
fn a_deleted_folder_is_seen_when_the_window_gets_the_focus() {
    let shop = Shop::new();
    let login = shop.add("shop-login", Some("feature/login"));
    with_shop(shop, |shop, w| async move {
        w.open(&shop.main).await;
        std::fs::remove_dir_all(&login).unwrap();
        w.store.set_window_active(true);
        w.until(|s| {
            let row = s.active_worktrees().and_then(|l| l.at(&text(&login)));
            row.is_some_and(|w| w.missing.is_some())
        })
        .await;
    });
}

// ---------------------------------------------------------------------- making one

/// Fills and submits "New worktree", and waits for its tab.
async fn create(w: &Window, fill: impl FnOnce(&AppStore)) -> PathBuf {
    let before = w.tabs().len();
    fill(&w.store);
    w.until(|s| {
        s.new_worktree
            .as_ref()
            .is_some_and(|f| !f.folder.is_empty())
    })
    .await;
    w.store.submit_new_worktree();
    w.until(|s| s.modal.is_none() && s.tabs.len() == before + 1)
        .await;
    PathBuf::from(w.st().active_tab().unwrap().path.clone().unwrap())
}

#[test]
fn an_existing_branch_a_new_one_and_a_remote_one_are_added_and_undone() {
    let shop = Shop::new();
    let origin = shop.at("origin.git");
    shop.git(&["branch", "topic"]);
    shop.git(&["clone", "-q", "--bare", ".", &text(&origin)]);
    shop.git(&["branch", "-D", "topic"]);
    shop.git(&["remote", "add", "origin", &text(&origin)]);
    shop.git(&["fetch", "-q", "origin"]);
    with_shop(shop, |shop, w| async move {
        w.open(&shop.main).await;
        let made = create(&w, |s| s.open_new_worktree_for("feature/login")).await;
        assert_eq!(made, shop.at("shop-feature-login"));
        assert_eq!(w.tabs(), ["shop", "shop-feature-login"]);
        assert_eq!(w.st().repo.as_ref().unwrap().head_name, "feature/login");
        w.store.activate_tab(0);
        w.undo().await;
        assert!(!made.exists());
        assert!(shop.branch_exists("feature/login"));
        // The tab of the folder that Undo removed closes.
        w.until(|s| s.tabs.len() == 1).await;

        let made = create(&w, |s| {
            s.open_new_worktree_at("origin/main");
            s.set_worktree_name("fix/totals");
        })
        .await;
        assert_eq!(made, shop.at("shop-fix-totals"));
        // New work does not follow the branch it started at.
        let upstream = ["config", "--get", "branch.fix/totals.remote"];
        assert_ne!(shop.iso.run(&made, &upstream).code, 0);
        w.store.activate_tab(0);
        w.undo().await;
        assert!(!made.exists() && !shop.branch_exists("fix/totals"));
        w.until(|s| s.tabs.len() == 1).await;

        let made = create(&w, |s| s.open_new_worktree_for("origin/topic")).await;
        assert_eq!(made, shop.at("shop-topic"));
        assert_eq!(
            shop.git_in(&made, &["rev-parse", "--abbrev-ref", "topic@{upstream}"]),
            "origin/topic"
        );
        w.store.activate_tab(0);
        w.undo().await;
        assert!(!made.exists() && !shop.branch_exists("topic"));
    });
}

#[test]
fn the_suggested_folder_is_free_and_the_folder_home_finds_the_worktree() {
    let shop = Shop::new();
    std::fs::create_dir(shop.at("shop-feature-login")).unwrap();
    std::fs::write(shop.at("shop-feature-login").join("mine.txt"), "x").unwrap();
    with_shop(shop, |shop, w| async move {
        w.open(&shop.main).await;
        w.store.open_new_worktree_for("feature/login");
        let free = text(&shop.at("shop-feature-login-2"));
        w.until(|s| s.new_worktree.as_ref().unwrap().folder == free)
            .await;
        // A folder that is taken is refused in words.
        w.store
            .set_worktree_folder(text(&shop.at("shop-feature-login")));
        w.store.submit_new_worktree();
        w.until(|s| {
            let form = s.new_worktree.as_ref().unwrap();
            form.errors.contains_key(&WorktreeField::Folder)
        })
        .await;
        w.store.set_worktree_folder(free.clone());
        w.store.submit_new_worktree();
        w.until(|s| s.tabs.len() == 2).await;
        let scan = ok(w
            .bridge
            .scan_folder_repos(text(&shop.code), "scan".to_owned(), 0, o())
            .await);
        let mut found: Vec<&str> = scan.repos.iter().map(|r| r.rel.as_str()).collect();
        found.sort_unstable();
        assert_eq!(found, ["shop", "shop-feature-login-2"]);
    });
}

#[test]
fn a_branch_in_use_is_not_checked_out_or_deleted() {
    let shop = Shop::new();
    let login = shop.add("shop-login", Some("feature/login"));
    with_shop(shop, |shop, w| async move {
        w.open(&shop.main).await;
        w.store
            .checkout_branch("feature/login", CheckoutPolicy::Refuse);
        let toast = w.st().toasts.last().cloned().unwrap();
        assert_eq!(
            toast.msg,
            "feature/login is checked out in the worktree shop-login"
        );
        w.store.delete_branch("feature/login");
        assert!(w.st().confirm.is_none());
        toast.actions[0].run.run();
        w.until(|s| s.tabs.len() == 2).await;
        assert_eq!(
            w.st().active_tab().unwrap().path.as_deref(),
            Some(text(&login).as_str())
        );
        // Seen from there, the main folder has `main`.
        w.until(|s| s.worktree_of_branch("main").is_some()).await;
    });
}

// ---------------------------------------------------------------------- removing one

#[test]
fn a_clean_worktree_goes_and_undo_brings_it_back() {
    let shop = Shop::new();
    let login = shop.add("shop-login", Some("feature/login"));
    with_shop(shop, |shop, w| async move {
        w.open(&shop.main).await;
        w.ask(&login).await;
        assert!(w.lost().is_empty());
        w.remove().await;
        assert!(!login.exists());
        assert!(shop.branch_exists("feature/login"));
        w.until(|s| s.active_worktrees().is_some_and(|l| l.list.len() == 1))
            .await;
        w.undo().await;
        assert!(login.join("cart.txt").exists());
        w.until(|s| s.active_worktrees().is_some_and(|l| l.list.len() == 2))
            .await;
    });
}

#[test]
fn changed_and_new_files_are_named_before_they_go() {
    let shop = Shop::new();
    let login = shop.add("shop-login", Some("feature/login"));
    std::fs::write(login.join("cart.txt"), "two\n").unwrap();
    std::fs::write(login.join("new.txt"), "new\n").unwrap();
    with_shop(shop, |shop, w| async move {
        w.open(&shop.main).await;
        w.ask(&login).await;
        assert_eq!(
            w.lost(),
            ["1 changed file: cart.txt", "1 new file: new.txt"]
        );
        // Closing the question changes nothing.
        w.store.close_modal();
        assert!(login.join("new.txt").exists());
        w.ask(&login).await;
        w.remove().await;
        assert!(!login.exists());
    });
}

#[test]
fn ignored_files_are_named_because_git_deletes_them_without_a_word() {
    let shop = Shop::new();
    let login = shop.add("shop-login", Some("feature/login"));
    std::fs::write(login.join(".env"), "KEY=1\n").unwrap();
    std::fs::create_dir(login.join("target")).unwrap();
    std::fs::write(login.join("target/app"), "x").unwrap();
    with_shop(shop, |shop, w| async move {
        w.open(&shop.main).await;
        w.ask(&login).await;
        assert_eq!(
            w.lost(),
            [
                "Local settings that git ignores: .env",
                "Other ignored files, such as build output: target/"
            ]
        );
        w.remove().await;
        assert!(!login.exists());
    });
}

#[test]
fn a_rebase_and_commits_that_nothing_holds_are_named() {
    let shop = Shop::new();
    let rebasing = shop.add("rebasing", Some("feature/login"));
    let detached = shop.add("detached", None);
    std::fs::write(rebasing.join("cart.txt"), "theirs\n").unwrap();
    shop.git_in(&rebasing, &["commit", "-qam", "Theirs"]);
    std::fs::write(shop.main.join("cart.txt"), "ours\n").unwrap();
    shop.git(&["commit", "-qam", "Ours"]);
    assert!(shop.iso.run(&rebasing, &["rebase", "main"]).code != 0);
    shop.commit_in(&detached, "one.txt");
    shop.commit_in(&detached, "two.txt");
    with_shop(shop, |shop, w| async move {
        w.open(&shop.main).await;
        w.ask(&rebasing).await;
        let lost = w.lost();
        assert!(
            lost.contains(&"The rebase in progress".to_owned())
                && lost.contains(&"1 file with conflicts: cart.txt".to_owned()),
            "{lost:?}"
        );
        w.store.close_modal();
        w.ask(&detached).await;
        assert_eq!(w.lost(), ["2 commits that no branch, tag or remote has"]);
        w.remove().await;
        assert!(!detached.exists());
        // The commits were named; Undo still brings them back.
        w.undo().await;
        assert!(detached.join("two.txt").exists());
    });
}

#[test]
fn a_locked_worktree_is_unlocked_before_the_question() {
    let shop = Shop::new();
    let login = shop.add("shop-login", Some("feature/login"));
    shop.git(&[
        "worktree",
        "lock",
        "--reason",
        "agent at work",
        &text(&login),
    ]);
    with_shop(shop, |shop, w| async move {
        w.open(&shop.main).await;
        w.store.ask_remove_worktree(&text(&login));
        let confirm = w.st().confirm.clone().unwrap();
        assert!(confirm.body.contains("agent at work"));
        assert!(w.st().remove_worktree.is_none() && login.exists());
        w.store.run_confirm();
        w.answerable().await;
        w.remove().await;
        assert!(!login.exists());
    });
}

#[test]
fn files_that_change_while_the_question_is_open_are_asked_about() {
    let shop = Shop::new();
    let login = shop.add("shop-login", Some("feature/login"));
    with_shop(shop, |shop, w| async move {
        w.open(&shop.main).await;
        w.store.open_worktree(&text(&login));
        w.until(|s| s.tabs.len() == 2 && s.opening.is_none()).await;
        w.store.activate_tab(0);
        w.ask(&login).await;
        std::fs::write(login.join("late.txt"), "late\n").unwrap();
        w.store.confirm_remove_worktree();
        w.until(|s| s.remove_worktree.as_ref().is_some_and(|q| q.again))
            .await;
        assert_eq!(w.lost(), ["1 new file: late.txt"]);
        assert!(login.join("late.txt").exists());
        assert_eq!(w.tabs(), ["shop", "shop-login"]);
        // Its tab closes with it, and only then.
        w.remove().await;
        assert!(!login.exists());
        assert_eq!(w.tabs(), ["shop"]);
    });
}

#[cfg(unix)]
#[test]
fn a_folder_that_git_could_only_partly_delete_is_said_so() {
    use std::os::unix::fs::PermissionsExt as _;
    let shop = Shop::new();
    let login = shop.add("shop-login", Some("feature/login"));
    std::fs::create_dir(login.join("target")).unwrap();
    std::fs::write(login.join("target/app"), "x").unwrap();
    with_shop(shop, |shop, w| async move {
        w.open(&shop.main).await;
        w.ask(&login).await;
        let mode = |m| {
            let to = std::fs::Permissions::from_mode(m);
            std::fs::set_permissions(login.join("target"), to).unwrap();
        };
        mode(0o500);
        w.store.confirm_remove_worktree();
        w.until(|s| s.modal.is_none()).await;
        mode(0o700);
        assert_eq!(
            w.st().toasts.last().unwrap().msg,
            "Git forgot the worktree shop-login, but could not delete its folder"
        );
        assert!(login.join("target/app").exists());
        assert!(shop.branch_exists("feature/login"));
    });
}

#[test]
fn the_branch_goes_too_only_when_asked_and_undo_brings_it_back() {
    let shop = Shop::new();
    let login = shop.add("shop-login", Some("feature/login"));
    shop.commit_in(&login, "login.txt");
    let tip = shop.git(&["rev-parse", "feature/login"]);
    with_shop(shop, |shop, w| async move {
        w.open(&shop.main).await;
        w.ask(&login).await;
        let q = w.st().remove_worktree.clone().unwrap();
        assert_eq!(q.branch(), Some("feature/login"));
        assert_eq!(
            q.branch_note().unwrap(),
            "feature/login isn't merged: 1 commit is only on it."
        );
        w.store.set_worktree_delete_branch(true);
        w.remove().await;
        assert!(!login.exists() && !shop.branch_exists("feature/login"));
        w.undo().await;
        assert_eq!(shop.git(&["rev-parse", "feature/login"]), tip);
        assert!(login.join("login.txt").exists());
    });
}

#[test]
fn clean_up_forgets_the_missing_ones_and_keeps_locked_ones() {
    let shop = Shop::new();
    let gone = shop.add("gone", Some("feature/login"));
    let away = shop.add("away", None);
    shop.git(&["worktree", "lock", &text(&away)]);
    std::fs::remove_dir_all(&gone).unwrap();
    std::fs::remove_dir_all(&away).unwrap();
    with_shop(shop, |shop, w| async move {
        w.open(&shop.main).await;
        w.store.ask_clean_up_worktrees();
        let body = w.st().confirm.clone().unwrap().body;
        assert!(body.contains(&text(&gone)) && !body.contains(&text(&away)));
        w.store.run_confirm();
        w.until(|s| s.active_worktrees().is_some_and(|l| l.list.len() == 2))
            .await;
        assert_eq!(w.names(), ["shop", "away"]);
        assert!(shop.branch_exists("feature/login"));
    });
}

// ---------------------------------------------------------------------- tabs and names

#[test]
fn two_tabs_of_one_repository_keep_their_own_state_and_see_each_other() {
    let shop = Shop::new();
    let login = shop.add("shop-login", Some("feature/login"));
    std::fs::write(login.join("new.txt"), "new\n").unwrap();
    with_shop(shop, |shop, w| async move {
        w.open(&shop.main).await;
        w.store.open_worktree(&text(&login));
        w.until(|s| s.tabs.len() == 2 && s.repo.as_ref().is_some_and(|r| r.name == "shop-login"))
            .await;
        assert_eq!(w.st().repo.as_ref().unwrap().head_name, "feature/login");
        assert_eq!(w.st().wip.len(), 1);
        w.store.activate_tab(0);
        assert_eq!(w.st().repo.as_ref().unwrap().head_name, "main");
        assert!(w.st().wip.is_empty());

        // Made here, known there: the branch and the worktree.
        let made = create(&w, |s| {
            s.open_new_worktree();
            s.set_worktree_name("fix");
        })
        .await;
        let login_tab = w
            .st()
            .tabs
            .iter()
            .position(|t| t.name == "shop-login")
            .unwrap();
        w.store.activate_tab(login_tab);
        w.until(|s| {
            let branches = &s.repo.as_ref().unwrap().branches;
            branches.iter().any(|b| b.name == "fix")
                && s.active_worktrees()
                    .is_some_and(|l| l.at(&text(&made)).is_some())
        })
        .await;
        // The worktree in front can't remove itself.
        w.store.ask_remove_worktree(&text(&login));
        assert_ne!(w.st().modal, Some(Modal::RemoveWorktree));
        assert!(login.exists());
    });
}

#[test]
fn strange_folder_names_are_added_opened_and_removed() {
    with_window(|shop, w| async move {
        w.open(&shop.main).await;
        for (i, name) in ["with space", "año ñandú", "Ana’s 'x'", "🚀 rocket", "-dash"]
            .into_iter()
            .enumerate()
        {
            let folder = shop.at(name);
            let made = create(&w, |s| {
                s.open_new_worktree();
                s.set_worktree_name(format!("b{i}"));
                s.set_worktree_folder(text(&folder));
            })
            .await;
            assert_eq!(made, folder, "{name}");
            w.store.activate_tab(0);
            w.until(|s| {
                s.active_worktrees()
                    .is_some_and(|l| l.at(&text(&folder)).is_some_and(|w| w.changes == Some(0)))
            })
            .await;
            w.ask(&folder).await;
            w.remove().await;
            assert!(!folder.exists(), "{name}");
            assert_eq!(w.tabs(), ["shop"], "{name}");
        }
    });
}

#[cfg(target_os = "macos")]
#[test]
fn a_worktree_under_tmp_is_one_folder_with_its_private_name() {
    let shop = Shop::new();
    let tmp = tempfile::Builder::new()
        .prefix("gitaverse-worktrees-")
        .tempdir_in("/tmp")
        .unwrap();
    let path = tmp.path().join("shop-tmp");
    shop.git(&["worktree", "add", "-q", &text(&path), "feature/login"]);
    let real = std::fs::canonicalize(&path).unwrap();
    assert!(text(&real).starts_with("/private/tmp/"));
    with_shop(shop, |shop, w| async move {
        w.open(&path).await;
        assert!(w.row(&real).unwrap().is_current);
        w.open(&shop.main).await;
        w.store.open_worktree(&text(&real));
        w.until(|s| s.active == 0).await;
        assert_eq!(w.tabs().len(), 2);
        // Its tab closes with it, whatever the spelling.
        w.store.activate_tab(1);
        w.ask(&real).await;
        w.remove().await;
        assert!(!path.exists());
        assert_eq!(w.tabs(), ["shop"]);
    });
}
