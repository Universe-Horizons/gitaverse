//! `check-a11y`: the accessibility check of the desktop app on Linux, without a screen reader
//! (docs/documentation/accessibility.md; ADR-0004 decision 9, ADR-0006 decision 5).
//!
//! The task builds `gitaverse`, runs `gitaverse --dump-a11y <file>` in an isolated session and
//! checks the trees it writes against [`RULES`]:
//!
//! - `dbus-run-session` gives the run its own session bus, and `at-spi-bus-launcher` its own
//!   accessibility bus; setting `org.a11y.Status.IsEnabled` on it is what makes AccessKit (and
//!   so GPUI) activate accessibility, as a screen reader starting would;
//! - `xvfb-run` gives it a private X display;
//! - `HOME`, the XDG directories and `XDG_RUNTIME_DIR` point into `target/a11y`, so nothing of
//!   the user's session, configuration or display is read or touched.
//!
//! The dump walks the start screen, the demo repository, the palette, every dialog, a
//! confirmation and a toast (`gitaverse-desktop`'s `a11y_dump` module); each screen's tree is
//! GPUI's `Window::debug_a11y_tree_json`, which is the AccessKit tree the platform adapter
//! (AT-SPI on Linux) serves. No AT-SPI client is involved, so the check needs no Python and no
//! screen reader; what a screen reader then says is the manual checklist of the accessibility
//! guide.
//!
//! `--dump <file>` checks an existing dump without running anything.

use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use gitaverse_kernel::{ErrorCode, Result};
use serde_json::Value;

use crate::{Args, cargo_program, io_error, read_text, xtask_error};

/// The format the desktop's dump writes (`gitaverse_desktop`'s `a11y_dump::FORMAT`).
pub const FORMAT: &str = "gitaverse-a11y-dump/1";

/// How long the run may take before it is stopped (the app gives up after about 30 s without
/// accessibility, and walks its screens in about 12 s).
const RUN_TIMEOUT: Duration = Duration::from_secs(180);

/// The Debian and Ubuntu packages the run needs.
pub const APT_PACKAGES: &str = "dbus-daemon at-spi2-core libglib2.0-bin xvfb xauth";

/// Where distributions install `at-spi-bus-launcher` (it is not on `PATH`).
const LAUNCHER_DIRS: [&str; 5] = [
    "/usr/libexec",
    "/usr/lib/at-spi2-core",
    "/usr/lib/at-spi2",
    "/usr/lib/x86_64-linux-gnu/at-spi2-core",
    "/usr/lib/aarch64-linux-gnu/at-spi2-core",
];

/// The session the app runs in, inside `dbus-run-session`: start the accessibility bus, wait
/// for it, switch accessibility on, then run the app on a private X display.
/// Arguments: the bus launcher, the app, the dump file.
const SESSION_SCRIPT: &str = r#"set -u
launcher=$1; app=$2; out=$3
"$launcher" --launch-immediately &
bus=$!
trap 'kill $bus 2>/dev/null' EXIT
tries=0
until gdbus call --session --dest org.a11y.Bus --object-path /org/a11y/bus \
    --method org.a11y.Bus.GetAddress >/dev/null 2>&1; do
  tries=$((tries + 1))
  if [ "$tries" -gt 100 ]; then echo "check-a11y: the accessibility bus did not start" >&2; exit 3; fi
  sleep 0.1
done
gdbus call --session --dest org.a11y.Bus --object-path /org/a11y/bus \
  --method org.freedesktop.DBus.Properties.Set org.a11y.Status IsEnabled "<true>" >/dev/null || exit 3
xvfb-run -a -s "-screen 0 1920x1080x24 -nolisten tcp" "$app" --dump-a11y "$out"
"#;

// ------------------------------------------------------------------ the rules

/// Which screens of the dump a rule applies to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Screens {
    /// Every screen.
    All,
    /// The screen with this name.
    Named(&'static str),
    /// Every screen whose name starts with this.
    Prefix(&'static str),
}

impl Screens {
    fn matches(self, name: &str) -> bool {
        match self {
            Self::All => true,
            Self::Named(n) => name == n,
            Self::Prefix(p) => name.starts_with(p),
        }
    }

    fn matches_any(self, names: &[&str]) -> bool {
        names.iter().any(|n| self.matches(n))
    }
}

/// How a name must look.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Name {
    /// Not empty (after trimming).
    NonEmpty,
    /// Exactly this.
    Is(&'static str),
    /// Starts with this.
    StartsWith(&'static str),
    /// Contains this.
    Contains(&'static str),
    /// Ends with this.
    EndsWith(&'static str),
}

impl Name {
    fn matches(self, label: &str) -> bool {
        match self {
            Self::NonEmpty => !label.trim().is_empty(),
            Self::Is(s) => label == s,
            Self::StartsWith(s) => label.starts_with(s),
            Self::Contains(s) => label.contains(s),
            Self::EndsWith(s) => label.ends_with(s),
        }
    }
}

/// What a rule asks of a screen's tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Expect {
    /// Every interactive node (an interactive role, or a node that takes a click) has a name.
    InteractiveNamed,
    /// The root is a `Window` with this name.
    Root(&'static str),
    /// At least one node with one of these roles and a matching name.
    Node(&'static [&'static str], Name),
    /// A `Dialog` or `AlertDialog` with a name, holding the keyboard focus (focus moves into a
    /// dialog when it opens, rust-coding-standards.md §15.5).
    Dialog,
    /// A virtualised list with this name: it reports its whole size (`size_of_set`), and each
    /// of its items has a name and its own position below that size; at most one is selected.
    VirtualList(&'static str),
    /// A virtualised tree whose name matches: it reports its size (`size_of_set`), and each of
    /// its items (`TreeItem` below it) has a name, a level of at least 1 and a position below
    /// its own set size; at most one is selected, and the active descendant, when reported, is
    /// a node of the dump (a rendered row, never one scrolled away).
    VirtualTree(Name),
    /// A text input with this name exists, and no node with this name exposes a value (a
    /// masked secret field, ADR-0007).
    NoValue(&'static str),
    /// No node has a matching name (a label that must never be shown).
    NoNode(Name),
}

/// A rule: where it applies, what it expects, and why (printed with a failure).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rule {
    /// The screens it checks; a rule whose screens are missing from the dump fails.
    pub screens: Screens,
    /// What it expects.
    pub expect: Expect,
    /// The requirement it stands for.
    pub why: &'static str,
}

/// The roles a user operates; a node with one of them needs a name.
pub const INTERACTIVE_ROLES: [&str; 21] = [
    "Button",
    "CheckBox",
    "ComboBox",
    "DisclosureTriangle",
    "EditableComboBox",
    "Link",
    "ListBoxOption",
    "ListItem",
    "MenuItem",
    "MenuItemCheckBox",
    "MenuItemRadio",
    "MultilineTextInput",
    "RadioButton",
    "SearchInput",
    "Slider",
    "SpinButton",
    "Switch",
    "Tab",
    "TextInput",
    "ToggleButton",
    "TreeItem",
];

/// The checks (docs/documentation/accessibility.md, "What is exposed").
pub const RULES: &[Rule] = &[
    Rule {
        screens: Screens::All,
        expect: Expect::Root("Gitaverse"),
        why: "the window is named after the app",
    },
    Rule {
        screens: Screens::All,
        expect: Expect::InteractiveNamed,
        why: "every interactive element has an accessible name (§15.5)",
    },
    Rule {
        screens: Screens::Named("start"),
        expect: Expect::Node(&["Heading"], Name::Is("Open a repository")),
        why: "the start screen has its heading",
    },
    Rule {
        screens: Screens::Named("start"),
        expect: Expect::Node(&["TabList"], Name::Is("Repositories")),
        why: "the repository tabs are a named tab list",
    },
    Rule {
        screens: Screens::Named("opening"),
        expect: Expect::Node(&["ProgressIndicator"], Name::StartsWith("Opening ")),
        why: "opening a folder shows a progress indicator named after it",
    },
    Rule {
        screens: Screens::Named("repository"),
        expect: Expect::VirtualList("Commit graph"),
        why: "the graph is a list of commits that reports its full size (ADR-0004 decision 9)",
    },
    Rule {
        screens: Screens::Named("repository"),
        expect: Expect::Node(&["ListItem"], Name::StartsWith("Working changes, ")),
        why: "the first item of the history is the working changes with their number of files",
    },
    Rule {
        screens: Screens::Named("repository"),
        expect: Expect::Node(&["Button"], Name::StartsWith("develop, HEAD, ")),
        why: "a branch's pill says its name, that it is checked out and how it stands",
    },
    Rule {
        screens: Screens::Named("repository"),
        expect: Expect::Node(
            &["Button"],
            Name::EndsWith(", checked out in gitaverse-demo-oauth"),
        ),
        why: "the pill of a branch that another worktree has says where it is",
    },
    Rule {
        screens: Screens::Named("repository"),
        expect: Expect::NoNode(Name::Contains("deleted branch")),
        why: "no lane is called \"deleted branch\": history is named after where it came from",
    },
    Rule {
        screens: Screens::Named("repository"),
        expect: Expect::Node(&["Heading"], Name::StartsWith("Unstaged")),
        why: "the working changes have their Unstaged heading",
    },
    Rule {
        screens: Screens::Named("repository"),
        expect: Expect::Node(&["ContentInfo"], Name::Is("Status")),
        why: "the status bar is a named region",
    },
    Rule {
        screens: Screens::Named("repository"),
        expect: Expect::Node(&["Label"], Name::StartsWith("Branch ")),
        why: "the status bar's text (branch, ahead and behind) is exposed",
    },
    Rule {
        screens: Screens::Prefix("changed-files-commit"),
        expect: Expect::VirtualTree(Name::StartsWith("Changed files in ")),
        why: "a commit's changed files are a tree that reports its size, levels and positions",
    },
    Rule {
        screens: Screens::Prefix("changed-files-commit"),
        expect: Expect::Node(&["Button"], Name::StartsWith("UI: ")),
        why: "the composition bar's segments are buttons named after what they measure",
    },
    Rule {
        screens: Screens::Named("changed-files-wip"),
        expect: Expect::VirtualTree(Name::Is("Unstaged changes")),
        why: "the unstaged files are a tree that reports its size, levels and positions",
    },
    Rule {
        screens: Screens::Named("changed-files-wip"),
        expect: Expect::VirtualTree(Name::Is("Staged changes")),
        why: "the staged files are a tree that reports its size, levels and positions",
    },
    Rule {
        screens: Screens::Named("changed-files-wip"),
        expect: Expect::Node(&["Button"], Name::StartsWith("UI: ")),
        why: "the working copy's composition bar names its segments",
    },
    Rule {
        screens: Screens::Named("merged-work"),
        expect: Expect::Node(
            &["ListItem"],
            Name::Contains(", merged feature/word-diff, 3 commits, lane "),
        ),
        why: "a merge with folded work says so in its name",
    },
    Rule {
        screens: Screens::Named("merged-work"),
        expect: Expect::Node(
            &["Button"],
            Name::Is("Show 3 commits merged from feature/word-diff"),
        ),
        why: "a merge's chip is a named button",
    },
    Rule {
        screens: Screens::Named("merged-work"),
        expect: Expect::Node(&["Button"], Name::StartsWith("Word diff: tokenise lines, ")),
        why: "the details panel lists the folded commits as buttons",
    },
    Rule {
        screens: Screens::Named("merged-lanes"),
        expect: Expect::Node(&["Button"], Name::StartsWith("feature/word-diff")),
        why: "with merged work shown, its pill is named after the merged branch",
    },
    Rule {
        screens: Screens::Named("merged-lanes"),
        expect: Expect::NoNode(Name::Contains("deleted branch")),
        why: "no lane of merged work is called \"deleted branch\"",
    },
    Rule {
        screens: Screens::Named("palette"),
        expect: Expect::Dialog,
        why: "the command palette is a dialog",
    },
    Rule {
        screens: Screens::Named("palette-branches"),
        expect: Expect::Dialog,
        why: "Go to branch is a dialog",
    },
    Rule {
        screens: Screens::Named("palette-branches"),
        expect: Expect::Node(&["Dialog"], Name::Is("Go to branch")),
        why: "Go to branch is named for what it does",
    },
    Rule {
        screens: Screens::Named("palette-branches"),
        expect: Expect::Node(
            &["ComboBox"],
            Name::Is("Go to a branch, tag or merged work"),
        ),
        why: "Go to branch's query names what it searches",
    },
    Rule {
        screens: Screens::Named("palette-branches"),
        expect: Expect::Node(&["ListBoxOption"], Name::Is("main")),
        why: "Go to branch lists the branches by name",
    },
    Rule {
        screens: Screens::Prefix("dialog-"),
        expect: Expect::Dialog,
        why: "every dialog has the Dialog role, a name and the focus",
    },
    Rule {
        screens: Screens::Named("worktree-menu"),
        expect: Expect::Node(&["Menu"], Name::NonEmpty),
        why: "the menu of a worktree has a name",
    },
    Rule {
        screens: Screens::Named("worktree-menu"),
        expect: Expect::Node(&["MenuItem"], Name::Is("Remove…")),
        why: "the actions of a worktree are named menu items",
    },
    Rule {
        screens: Screens::Named("dialog-new-worktree"),
        expect: Expect::Node(&["Dialog"], Name::Is("New worktree")),
        why: "the dialog is named by its title",
    },
    Rule {
        screens: Screens::Named("dialog-new-worktree"),
        expect: Expect::Node(&["TextInput"], Name::Is("Branch name")),
        why: "the new branch is a named text field",
    },
    Rule {
        screens: Screens::Named("dialog-new-worktree"),
        expect: Expect::Node(&["ComboBox"], Name::Is("Starts at")),
        why: "where the branch starts is a named picker",
    },
    Rule {
        screens: Screens::Named("dialog-new-worktree"),
        expect: Expect::Node(&["TextInput"], Name::Is("Folder")),
        why: "the folder is a named text field",
    },
    Rule {
        screens: Screens::Named("dialog-new-worktree"),
        expect: Expect::Node(&["Alert"], Name::NonEmpty),
        why: "what is wrong with a field is an alert",
    },
    Rule {
        screens: Screens::Named("dialog-new-worktree-existing"),
        expect: Expect::Node(&["ComboBox"], Name::Is("Filter branches")),
        why: "the filter of the branches is named",
    },
    Rule {
        screens: Screens::Named("dialog-new-worktree-existing"),
        expect: Expect::Node(
            &["ListBoxOption"],
            Name::Is("feature/oauth-login, checked out in gitaverse-demo-oauth"),
        ),
        why: "a branch in use says where in its name",
    },
    Rule {
        screens: Screens::Named("dialog-remove-worktree"),
        expect: Expect::Node(
            &["Dialog"],
            Name::Is("Remove the worktree gitaverse-demo-oauth?"),
        ),
        why: "the question names the worktree",
    },
    Rule {
        screens: Screens::Named("dialog-remove-worktree"),
        expect: Expect::Node(&["Label"], Name::Is("1 changed file: src/auth/oauth.ts")),
        why: "each thing that is lost is exposed as text",
    },
    Rule {
        screens: Screens::Named("dialog-remove-worktree"),
        expect: Expect::Node(&["CheckBox"], Name::StartsWith("Also delete the branch ")),
        why: "the branch goes only with a named check box",
    },
    Rule {
        screens: Screens::Named("dialog-remove-worktree"),
        expect: Expect::Node(&["Button"], Name::Is("Lose the changes and remove")),
        why: "the button says what it does",
    },
    Rule {
        screens: Screens::Prefix("dialog-profile"),
        expect: Expect::Node(&["Dialog"], Name::Is("Profile and git identity")),
        why: "the profile editor is a dialog named by its title",
    },
    Rule {
        screens: Screens::Prefix("dialog-profile"),
        expect: Expect::Node(&["TextInput"], Name::Is("Display name")),
        why: "the profile's display name is a named text field",
    },
    Rule {
        screens: Screens::Prefix("dialog-profile"),
        expect: Expect::Node(&["TextInput"], Name::Is("Name (user.name)")),
        why: "the git name field says which git setting it is",
    },
    Rule {
        screens: Screens::Prefix("dialog-profile"),
        expect: Expect::Node(&["TextInput"], Name::Is("Email (user.email)")),
        why: "the git email field says which git setting it is",
    },
    Rule {
        screens: Screens::Prefix("dialog-profile"),
        expect: Expect::Node(&["ComboBox"], Name::Is("SSH key in ~/.ssh")),
        why: "the keys found in ~/.ssh are a named list that fills both halves of the key",
    },
    Rule {
        screens: Screens::Prefix("dialog-profile"),
        expect: Expect::Node(&["TextInput"], Name::Is("SSH private key")),
        why: "the SSH key's private half is its own named field",
    },
    Rule {
        screens: Screens::Prefix("dialog-profile"),
        expect: Expect::Node(&["Button"], Name::Is("Browse for the SSH private key")),
        why: "the private key's file picker button says which half it chooses",
    },
    Rule {
        screens: Screens::Prefix("dialog-profile"),
        expect: Expect::Node(&["TextInput"], Name::Is("SSH public key (.pub)")),
        why: "the SSH key's public half is its own named field",
    },
    Rule {
        screens: Screens::Prefix("dialog-profile"),
        expect: Expect::Node(&["Button"], Name::Is("Browse for the SSH public key")),
        why: "the public key's file picker button says which half it chooses",
    },
    Rule {
        screens: Screens::Prefix("dialog-profile"),
        expect: Expect::Node(&["ComboBox"], Name::Is("Signing key")),
        why: "the key commits are signed with is a named choice",
    },
    Rule {
        screens: Screens::Prefix("dialog-profile"),
        expect: Expect::Node(
            &["CheckBox"],
            Name::Is("Use this identity for git (writes your global git config)"),
        ),
        why: "writing the global git config is a check box that says what it does",
    },
    Rule {
        screens: Screens::Prefix("dialog-profile"),
        expect: Expect::Node(&["Button"], Name::Is("Save")),
        why: "the profile editor saves with a named button",
    },
    Rule {
        screens: Screens::Prefix("dialog-profile"),
        expect: Expect::Node(&["Button"], Name::Is("Cancel")),
        why: "the profile editor can be left with a named button",
    },
    Rule {
        screens: Screens::Prefix("dialog-profile"),
        expect: Expect::Node(&["Button"], Name::Is("Alex Example, edit profile")),
        why: "the title bar's profile button is named after the profile and says it edits it",
    },
    Rule {
        screens: Screens::Named("dialog-profile-error"),
        expect: Expect::Node(&["Alert"], Name::StartsWith("Enter an email address")),
        why: "a save error is an alert under its field",
    },
    Rule {
        screens: Screens::Named("dialog-profile-ssh-error"),
        expect: Expect::Node(
            &["Alert"],
            Name::StartsWith("This public key does not belong"),
        ),
        why: "an SSH key problem found on save is an alert under its field",
    },
    Rule {
        screens: Screens::Named("dialog-profile-gpg"),
        expect: Expect::Node(&["TextInput"], Name::Is("GPG key id (user.signingkey)")),
        why: "signing with GPG shows the key id field, which says which git setting it is",
    },
    Rule {
        screens: Screens::Named("folder-home"),
        expect: Expect::Node(&["Button"], Name::Is("Open sketchbook")),
        why: "a folder without git opens its sketchbook from a named card",
    },
    Rule {
        screens: Screens::Named("folder-home"),
        expect: Expect::Node(&["Button"], Name::Is("Initialize git…")),
        why: "a folder without git offers to initialise it from a named card",
    },
    Rule {
        screens: Screens::Named("folder-home"),
        expect: Expect::Node(&["Button"], Name::Is("Reveal folder")),
        why: "a folder without git shows itself in the file browser from a named card",
    },
    Rule {
        screens: Screens::Named("folder-home"),
        expect: Expect::Node(&["Label"], Name::EndsWith(" · not a git repository")),
        why: "the folder home says which folder it shows and that it is not a repository",
    },
    Rule {
        screens: Screens::Named("folder-home"),
        expect: Expect::Node(&["Status"], Name::Is("Not a git repository")),
        why: "the status bar says the folder is not a git repository",
    },
    Rule {
        screens: Screens::Named("folder-home"),
        expect: Expect::Node(&["Button"], Name::Is("Initialize git")),
        why: "a folder tab's toolbar initialises git with a named button",
    },
    Rule {
        screens: Screens::Named("folder-home"),
        expect: Expect::Node(&["Button"], Name::Is("Initialize…")),
        why: "the status bar's Initialize link is a named button",
    },
    Rule {
        screens: Screens::Named("folder-home"),
        expect: Expect::VirtualList("Repositories in sketches"),
        why: "the repositories found below a folder are a list that reports its size and the position of each row",
    },
    Rule {
        screens: Screens::Named("folder-home"),
        expect: Expect::Node(
            &["ListItem"],
            Name::Is(
                "shop/api, branch main, 3 changed files, last commit fix login, 2 days ago, 2 services, data stores PostgreSQL and Redis, external systems Stripe and SendGrid, from the saved model, 1 new and 1 gone since it was saved",
            ),
        ),
        why: "a repository's row says where it is, its branch, its changes, its last commit and its services line (where it comes from and what changed since it was saved) in its name",
    },
    Rule {
        screens: Screens::Named("folder-home"),
        expect: Expect::Node(&["Button"], Name::StartsWith("Open all ")),
        why: "the header opens every repository listed with a named button",
    },
    Rule {
        screens: Screens::Named("dialog-init"),
        expect: Expect::Node(&["Dialog"], Name::Is("Initialize git repository")),
        why: "the init dialog is a dialog named by its title",
    },
    Rule {
        screens: Screens::Named("dialog-init"),
        expect: Expect::Node(&["Label"], Name::StartsWith("Folder ")),
        why: "the init dialog says which folder it initialises",
    },
    Rule {
        screens: Screens::Named("dialog-init"),
        expect: Expect::Node(&["TextInput"], Name::Is("Default branch")),
        why: "the default branch is a named text field",
    },
    Rule {
        screens: Screens::Named("dialog-init"),
        expect: Expect::Node(&["ComboBox"], Name::Is(".gitignore")),
        why: "the .gitignore template is a named picker",
    },
    Rule {
        screens: Screens::Named("dialog-init"),
        expect: Expect::Node(&["CheckBox"], Name::Is("Add a README.md")),
        why: "the README is a named check box",
    },
    Rule {
        screens: Screens::Named("dialog-init"),
        expect: Expect::Node(&["CheckBox"], Name::Is("Add a licence")),
        why: "the licence is a named check box",
    },
    Rule {
        screens: Screens::Named("dialog-init"),
        expect: Expect::Node(&["ComboBox"], Name::Is("Licence")),
        why: "the licence is chosen with a named picker",
    },
    Rule {
        screens: Screens::Named("dialog-init"),
        expect: Expect::Node(&["CheckBox"], Name::StartsWith("Make a first commit (as ")),
        why: "the first commit is a check box that says whose name it uses",
    },
    Rule {
        screens: Screens::Named("dialog-init"),
        expect: Expect::Node(&["Button"], Name::Is("Initialize")),
        why: "the init dialog initialises with a named button",
    },
    Rule {
        screens: Screens::Named("dialog-init"),
        expect: Expect::Node(&["Button"], Name::Is("Cancel")),
        why: "the init dialog can be left with a named button",
    },
    Rule {
        screens: Screens::Named("dialog-whats-new"),
        expect: Expect::Node(&["Dialog"], Name::Is("What's new in Gitaverse")),
        why: "the release notes are a dialog named by its title",
    },
    Rule {
        screens: Screens::Named("dialog-whats-new"),
        expect: Expect::Node(&["Heading"], Name::Is("New")),
        why: "each kind of change (New, Improved, Fixed) has a heading",
    },
    Rule {
        screens: Screens::Named("dialog-whats-new"),
        expect: Expect::Node(&["List"], Name::Is("New")),
        why: "each kind's notes are a list named by it",
    },
    Rule {
        screens: Screens::Named("dialog-whats-new"),
        expect: Expect::Node(&["Heading"], Name::Is("Fixed")),
        why: "the fixes have their own heading",
    },
    Rule {
        screens: Screens::Named("dialog-whats-new"),
        expect: Expect::Node(
            &["ListItem"],
            Name::StartsWith("Open any folder, even without git. "),
        ),
        why: "each note is a list item named by its title, then its text",
    },
    Rule {
        screens: Screens::Named("dialog-whats-new"),
        expect: Expect::Node(&["ListItem"], Name::StartsWith("Updated: ")),
        why: "a changed note says it was updated",
    },
    Rule {
        screens: Screens::Named("dialog-whats-new"),
        expect: Expect::Node(
            &["Button"],
            Name::Is("See all shortcuts: The shortcuts sheet is readable"),
        ),
        why: "a note's button says where it goes, then names its note",
    },
    Rule {
        screens: Screens::Named("dialog-whats-new"),
        expect: Expect::Node(&["Button"], Name::Is("Close what's new")),
        why: "the corner close button is named",
    },
    Rule {
        screens: Screens::Named("dialog-whats-new"),
        expect: Expect::Node(&["Button"], Name::Is("Close")),
        why: "the dialog closes with a named button",
    },
    Rule {
        screens: Screens::Named("confirm"),
        expect: Expect::Dialog,
        why: "a confirmation is a dialog",
    },
    Rule {
        screens: Screens::Named("toast"),
        expect: Expect::Node(
            &["Status", "Alert"],
            Name::StartsWith("Discarded changes to "),
        ),
        why: "a toast is announced as a status",
    },
    Rule {
        screens: Screens::Named("analysis-impact"),
        expect: Expect::Node(&["Button"], Name::StartsWith("Candidate (text match): ")),
        why: "unchanged code on the impact map is a button that says it is a text-match candidate",
    },
    Rule {
        screens: Screens::Named("analysis-impact"),
        expect: Expect::VirtualList("Impact list"),
        why: "the impact map's content is also a list, since its lines are invisible to assistive technology",
    },
    Rule {
        screens: Screens::Named("analysis-impact"),
        expect: Expect::Node(&["Dialog"], Name::StartsWith("Candidate ")),
        why: "a candidate's popover is named after its place",
    },
    Rule {
        screens: Screens::Named("analysis-ledger"),
        expect: Expect::VirtualList("Gained and lost"),
        why: "the ledger is a list that reports its size",
    },
    Rule {
        screens: Screens::Named("analysis-ledger"),
        expect: Expect::Node(&["Button"], Name::Is("Looks right")),
        why: "a review item's marks are named toggle buttons",
    },
    Rule {
        screens: Screens::Named("analysis-ledger"),
        expect: Expect::Node(&["Button"], Name::Is("Copy as PR notes")),
        why: "copying the ledger is a named button",
    },
    Rule {
        screens: Screens::Named("analysis-ledger"),
        expect: Expect::Node(&["Label"], Name::StartsWith("AI opinion: ")),
        why: "the model's risk call is labelled as an opinion",
    },
    Rule {
        screens: Screens::Named("analysis-tour"),
        expect: Expect::Node(&["ProgressIndicator"], Name::StartsWith("Step ")),
        why: "the tour says which step of how many it shows",
    },
    Rule {
        screens: Screens::Named("analysis-tour"),
        expect: Expect::Node(&["Button"], Name::Is("Next")),
        why: "Next is a button (the main control; keys are optional)",
    },
    Rule {
        screens: Screens::Named("analysis-tour"),
        expect: Expect::Node(&["Button"], Name::Is("Previous")),
        why: "Previous is a button",
    },
    Rule {
        screens: Screens::Prefix("analysis-"),
        expect: Expect::Node(&["Status", "Alert"], Name::NonEmpty),
        why: "the bottom pane has one live region for phases and errors",
    },
    Rule {
        screens: Screens::Named("analysis-consent"),
        expect: Expect::Dialog,
        why: "consent is a dialog that takes the focus",
    },
    Rule {
        screens: Screens::Named("analysis-consent"),
        expect: Expect::Node(&["Label"], Name::StartsWith("Cost: ")),
        why: "the consent dialog states the cost before anything is sent",
    },
    Rule {
        screens: Screens::Prefix("analysis-settings"),
        expect: Expect::Dialog,
        why: "the analysis settings are a dialog that takes the focus",
    },
    Rule {
        screens: Screens::Named("analysis-settings"),
        expect: Expect::Node(&["Label"], Name::StartsWith("Claude Code")),
        why: "with the default backend the settings state the Claude Code CLI's status",
    },
    Rule {
        screens: Screens::Named("analysis-settings-key"),
        expect: Expect::NoValue("API key"),
        why: "the masked API key field exposes no value (ADR-0007)",
    },
    Rule {
        screens: Screens::Named("analysis-running"),
        expect: Expect::Node(&["Status"], Name::StartsWith("Analysis running")),
        why: "a running analysis announces its phase",
    },
    Rule {
        screens: Screens::Prefix("architecture"),
        expect: Expect::Node(&["Button"], Name::Is("Architecture")),
        why: "the toolbar shows and hides Architecture with a named button",
    },
    Rule {
        screens: Screens::Prefix("architecture"),
        expect: Expect::Node(&["TabList"], Name::Is("Architecture diagrams")),
        why: "the diagrams are a tab list named Architecture diagrams",
    },
    Rule {
        screens: Screens::Prefix("architecture"),
        expect: Expect::Node(&["Tab"], Name::Is("Overview")),
        why: "the diagram tab Overview is a named tab",
    },
    Rule {
        screens: Screens::Prefix("architecture"),
        expect: Expect::Node(&["Tab"], Name::Is("Context")),
        why: "the diagram tab Context is a named tab",
    },
    Rule {
        screens: Screens::Prefix("architecture"),
        expect: Expect::Node(&["Tab"], Name::Is("Containers")),
        why: "the diagram tab Containers is a named tab",
    },
    Rule {
        screens: Screens::Prefix("architecture"),
        expect: Expect::Node(&["Tab"], Name::Is("Components")),
        why: "the diagram tab Components is a named tab",
    },
    Rule {
        screens: Screens::Prefix("architecture"),
        expect: Expect::Node(&["Tab"], Name::Is("Data")),
        why: "the diagram tab Data is a named tab",
    },
    Rule {
        screens: Screens::Prefix("architecture"),
        expect: Expect::Node(&["Tab"], Name::Is("Flows")),
        why: "the diagram tab Flows is a named tab",
    },
    Rule {
        screens: Screens::Prefix("architecture"),
        expect: Expect::Node(&["Tab"], Name::Is("CI/CD")),
        why: "the diagram tab CI/CD is a named tab",
    },
    Rule {
        screens: Screens::Prefix("architecture"),
        expect: Expect::Node(&["Tree"], Name::Is("Outline")),
        why: "the outline lists every part in a named tree",
    },
    Rule {
        screens: Screens::Prefix("architecture"),
        expect: Expect::Node(&["TreeItem"], Name::Is("api, service")),
        why: "an outline row is named after its part and its kind in words",
    },
    Rule {
        screens: Screens::Named("architecture-containers"),
        expect: Expect::Node(&["Group"], Name::StartsWith("Containers diagram: ")),
        why: "the canvas is a group named after its diagram, its parts and its links",
    },
    Rule {
        screens: Screens::Named("architecture-containers"),
        expect: Expect::Node(&["Button"], Name::Is("api, service")),
        why: "a part on the canvas is named after itself and its kind in words (ui-spec.md section 15.9)",
    },
    Rule {
        screens: Screens::Named("architecture-containers"),
        expect: Expect::Node(&["Button"], Name::EndsWith(", approximate")),
        why: "an inferred part says in its name that it is approximate",
    },
    Rule {
        screens: Screens::Named("architecture-containers"),
        expect: Expect::Node(&["Button"], Name::Is("Legend")),
        why: "the legend opens and closes with a named button",
    },
    Rule {
        screens: Screens::Named("architecture-containers"),
        expect: Expect::Node(&["Button"], Name::Is("Service or API, 1 part, highlight")),
        why: "a legend entry says its kind, how many parts and what it does",
    },
    Rule {
        screens: Screens::Named("architecture-containers"),
        expect: Expect::Node(&["Button", "ToggleButton"], Name::Is("Motion")),
        why: "motion along the links is switched with a named toggle",
    },
    Rule {
        screens: Screens::Named("architecture-containers"),
        expect: Expect::Node(&["Button"], Name::Is("Back to the changes")),
        why: "a selected part's Details ends with a named button back to the list of changes, as Escape",
    },
    Rule {
        screens: Screens::Named("dialog-arch-export"),
        expect: Expect::Node(&["Dialog"], Name::Is("Export architecture diagrams")),
        why: "the Export dialog is a dialog named by its title",
    },
    Rule {
        screens: Screens::Named("dialog-arch-export"),
        expect: Expect::Node(
            &["RadioButton"],
            Name::Is("docs/architecture.md, linked from README.md"),
        ),
        why: "each target of the export is a named radio button",
    },
    Rule {
        screens: Screens::Named("dialog-arch-export"),
        expect: Expect::Node(&["RadioButton"], Name::Is("README.md, as a section")),
        why: "each target of the export is a named radio button",
    },
    Rule {
        screens: Screens::Named("dialog-arch-export"),
        expect: Expect::Node(&["RadioButton"], Name::Is("Another file…")),
        why: "each target of the export is a named radio button",
    },
    Rule {
        screens: Screens::Named("dialog-arch-export"),
        expect: Expect::Node(&["CheckBox"], Name::Is("System context")),
        why: "each section of the export is a named check box",
    },
    Rule {
        screens: Screens::Named("dialog-arch-export"),
        expect: Expect::Node(&["CheckBox"], Name::Is("Containers")),
        why: "each section of the export is a named check box",
    },
    Rule {
        screens: Screens::Named("dialog-arch-export"),
        expect: Expect::Node(&["CheckBox"], Name::Is("Components")),
        why: "each section of the export is a named check box",
    },
    Rule {
        screens: Screens::Named("dialog-arch-export"),
        expect: Expect::Node(&["CheckBox"], Name::Is("Data model")),
        why: "each section of the export is a named check box",
    },
    Rule {
        screens: Screens::Named("dialog-arch-export"),
        expect: Expect::Node(&["CheckBox"], Name::Is("Key flows")),
        why: "each section of the export is a named check box",
    },
    Rule {
        screens: Screens::Named("dialog-arch-export"),
        expect: Expect::Node(&["CheckBox"], Name::Is("CI/CD")),
        why: "each section of the export is a named check box",
    },
    Rule {
        screens: Screens::Named("dialog-arch-export"),
        expect: Expect::Node(&["CheckBox"], Name::Is("Evidence tables")),
        why: "each section of the export is a named check box",
    },
    Rule {
        screens: Screens::Named("dialog-arch-export"),
        expect: Expect::Node(&["Button"], Name::Is("Cancel")),
        why: "the Export dialog is cancelled with a named button",
    },
    Rule {
        screens: Screens::Named("dialog-arch-export"),
        expect: Expect::Node(&["Button"], Name::Is("Export")),
        why: "the Export dialog writes the files with a named button",
    },
    Rule {
        screens: Screens::Named("architecture-changes"),
        expect: Expect::Node(&["Button"], Name::Contains("new since 30 days ago, added ")),
        why: "a new part says in its name that it is new, since when, and how old it is (ui-spec.md section 15.9)",
    },
    Rule {
        screens: Screens::Named("architecture-changes"),
        expect: Expect::Node(&["Button"], Name::Contains("removed since 30 days ago")),
        why: "a removed part says in its name that it is gone and since when: the word, never only the hatch",
    },
    Rule {
        screens: Screens::Named("architecture-changes"),
        expect: Expect::Node(&["Button"], Name::Contains("changed since 30 days ago")),
        why: "a changed part says in its name that it changed and since when: the word, never only the border",
    },
    Rule {
        screens: Screens::Named("architecture-changes"),
        expect: Expect::Node(&["Button"], Name::Is("Since: 30 days ago · 4 changes")),
        why: "the Since button names the baseline and how many changes it found",
    },
    Rule {
        screens: Screens::Named("architecture-changes"),
        expect: Expect::Node(&["Button"], Name::Is("New, 2 parts, show only these")),
        why: "a legend status entry says its status, how many parts and that it filters",
    },
    Rule {
        screens: Screens::Named("architecture-changes"),
        expect: Expect::Node(&["Label"], Name::Is("≤ 90 d")),
        why: "the legend's Fairly new group says in words how old each step is",
    },
    Rule {
        screens: Screens::Named("architecture-flows"),
        expect: Expect::Node(&["Group"], Name::Is("Checkout, sequence diagram")),
        why: "a flow's sequence diagram is one group named after the flow",
    },
    Rule {
        screens: Screens::Named("architecture-flows"),
        expect: Expect::Node(&["List"], Name::Is("Checkout, Steps")),
        why: "the steps of the shown flow are a numbered list named after it, because the lines of a canvas are invisible to a screen reader",
    },
    Rule {
        screens: Screens::Named("architecture-flows"),
        expect: Expect::Node(&["ListItem"], Name::Is("2. web to api: POST /checkout")),
        why: "each step is a named item with its number, its sender, its receiver and what it does",
    },
    Rule {
        screens: Screens::Named("architecture-flows"),
        expect: Expect::Node(&["Button"], Name::Is("api, service")),
        why: "a participant of a sequence is named after itself and its kind in words, as its card is",
    },
    Rule {
        screens: Screens::Named("architecture-flows"),
        expect: Expect::Node(&["Group"], Name::Is("Flow")),
        why: "once flows are found the flow picker (a named group of buttons) stands where the button Find flows with Claude was",
    },
    Rule {
        screens: Screens::Named("architecture-flows-consent"),
        expect: Expect::Dialog,
        why: "the dialog that asks before lines of code are sent takes the focus",
    },
    Rule {
        screens: Screens::Named("architecture-flows-consent"),
        expect: Expect::Node(&["Dialog"], Name::Is("Send these lines to Claude?")),
        why: "the dialog is named by its question, which says that lines of code, not a change, are sent",
    },
    Rule {
        screens: Screens::Named("architecture-flows-consent"),
        expect: Expect::Node(
            &["CheckBox"],
            Name::StartsWith("services/api/src/routes/orders.ts · lines "),
        ),
        why: "each file that goes is a named check box with its line ranges, so that it can be left out",
    },
    Rule {
        screens: Screens::Named("architecture-flows-consent"),
        expect: Expect::Node(&["CheckBox"], Name::Contains(", the whole file \u{b7} ")),
        why: "a short file that a window covers whole says so on its check box, so that no whole file goes unannounced",
    },
    Rule {
        screens: Screens::Named("architecture-flows-consent"),
        expect: Expect::Node(&["Document"], Name::StartsWith("Exact prompt, read-only, ")),
        why: "the dialog opens with the exact prompt shown, read-only and named with its line count, so that nothing leaves before it is seen (ADR-0009)",
    },
    Rule {
        screens: Screens::Named("architecture-flows-consent"),
        expect: Expect::Node(&["Button"], Name::Is("Hide prompt")),
        why: "the prompt shown at once can be hidden with a named button",
    },
    Rule {
        screens: Screens::Named("architecture-flows-consent"),
        expect: Expect::NoNode(Name::Contains("never whole files")),
        why: "flows can send a short file whole, so their dialog never says that whole files are never sent",
    },
    Rule {
        screens: Screens::Named("architecture-flows-consent"),
        expect: Expect::Node(&["Button"], Name::Is("Cancel")),
        why: "the dialog is cancelled with a named button",
    },
    Rule {
        screens: Screens::Named("architecture-flows-consent"),
        expect: Expect::Node(&["Button"], Name::Is("Send")),
        why: "the lines are sent only with a named button",
    },
    Rule {
        screens: Screens::Prefix("imagination-"),
        expect: Expect::Node(&["Tab"], Name::EndsWith(" · Imagination")),
        why: "Imagination opens in a tab named after its repository",
    },
    Rule {
        screens: Screens::Named("imagination-gallery"),
        expect: Expect::Node(&["Heading"], Name::Is("Imagination")),
        why: "the sketchbook's gallery has its heading",
    },
    Rule {
        screens: Screens::Named("imagination-gallery"),
        expect: Expect::Node(&["Button"], Name::StartsWith("Open ")),
        why: "each drawing of the gallery is a button named after the drawing",
    },
    Rule {
        screens: Screens::Named("imagination-new"),
        expect: Expect::Node(&["Group"], Name::Is("New drawing")),
        why: "the new-drawing dialog is a named group",
    },
    Rule {
        screens: Screens::Named("imagination-new"),
        expect: Expect::Node(&["Button"], Name::Is("Full HD · 1920 × 1080")),
        why: "each canvas size preset is a button named after its size",
    },
    Rule {
        screens: Screens::Named("imagination-new"),
        expect: Expect::Node(&["Button"], Name::Is("Create")),
        why: "the new-drawing dialog creates the drawing with a named button",
    },
    Rule {
        screens: Screens::Named("imagination-editor"),
        expect: Expect::Node(&["Canvas"], Name::Is("Drawing canvas")),
        why: "the editor's canvas is a named canvas",
    },
    Rule {
        screens: Screens::Named("imagination-editor"),
        expect: Expect::Node(&["Slider"], Name::NonEmpty),
        why: "the brush sliders are named sliders",
    },
    Rule {
        screens: Screens::Named("imagination-editor"),
        expect: Expect::Node(&["Label"], Name::StartsWith("Pen pressure: ")),
        why: "the editor says where pen pressure comes from",
    },
    Rule {
        screens: Screens::Named("imagination-editor"),
        expect: Expect::Node(&["Button"], Name::Is("Paint bucket (G)")),
        why: "the tool rail's paint bucket is a named button",
    },
    Rule {
        screens: Screens::Named("imagination-editor"),
        expect: Expect::Node(&["Button"], Name::StartsWith("Zoom: tap")),
        why: "the tool rail's zoom tool is a named button (pen-only navigation)",
    },
    Rule {
        screens: Screens::Named("imagination-editor"),
        expect: Expect::Node(&["Group"], Name::StartsWith("Navigation puck")),
        why: "the navigation puck says what its parts do",
    },
    Rule {
        screens: Screens::Named("imagination-editor"),
        expect: Expect::Node(&["Button"], Name::Is("Zoom in")),
        why: "the top bar's zoom buttons are named",
    },
    Rule {
        screens: Screens::Named("imagination-history"),
        expect: Expect::Node(&["List"], Name::Is("Versions of the drawing")),
        why: "the History panel lists the drawing's versions",
    },
    Rule {
        screens: Screens::Named("imagination-history"),
        expect: Expect::Node(&["ListItem"], Name::Contains(" · ")),
        why: "each version is named by its commit's summary, author and date",
    },
    Rule {
        screens: Screens::Named("imagination-compare"),
        expect: Expect::Node(&["Figure"], Name::StartsWith("Comparing ")),
        why: "the compare view names the two versions and what changed",
    },
    Rule {
        screens: Screens::Named("imagination-compare"),
        expect: Expect::Node(&["Button"], Name::Is("Restore this version")),
        why: "a version can be restored from the History panel",
    },
    Rule {
        screens: Screens::Named("imagination-fill"),
        expect: Expect::Node(&["Slider"], Name::Is("Tolerance")),
        why: "the paint bucket's tolerance is a named slider",
    },
    Rule {
        screens: Screens::Named("imagination-export"),
        expect: Expect::Node(&["Group"], Name::Is("Export PNG")),
        why: "the export options are a named group",
    },
    Rule {
        screens: Screens::Named("imagination-export"),
        expect: Expect::Node(&["Button"], Name::Is("Transparent background")),
        why: "the export's options are named buttons",
    },
    Rule {
        screens: Screens::Named("imagination-navigation"),
        expect: Expect::Node(&["Button"], Name::StartsWith("Back to ")),
        why: "a navigation tool offers the way back to the tool drawn with",
    },
    Rule {
        screens: Screens::Named("imagination-navigation"),
        expect: Expect::Node(&["Button"], Name::Is("Tap zooms out")),
        why: "the zoom tool's tap direction is a named toggle",
    },
    Rule {
        screens: Screens::Named("imagination-pen"),
        expect: Expect::Node(&["Group"], Name::Is("Pen pressure")),
        why: "the pen pressure settings are a named group",
    },
    Rule {
        screens: Screens::Named("imagination-pen"),
        expect: Expect::Node(&["Slider"], Name::Is("Soft … firm")),
        why: "the pressure curve is a named slider",
    },
    Rule {
        screens: Screens::Named("imagination-pen"),
        expect: Expect::Node(&["Slider"], Name::Is("Minimum width")),
        why: "the pressure minimum is a named slider",
    },
    Rule {
        screens: Screens::Named("imagination-pages"),
        expect: Expect::Node(&["List"], Name::Is("Pages")),
        why: "the page overview lists the drawing's pages",
    },
    Rule {
        screens: Screens::Named("imagination-pages"),
        expect: Expect::Node(&["ListItem"], Name::StartsWith("Page ")),
        why: "each page is named by its number and name",
    },
    Rule {
        screens: Screens::Named("imagination-pages"),
        expect: Expect::Node(&["Button"], Name::StartsWith("Page 2 of 2")),
        why: "the page bar says which page is shown, and goes to a typed page number",
    },
    Rule {
        screens: Screens::Named("imagination-pages"),
        expect: Expect::Node(&["Button"], Name::Is("Add page")),
        why: "a page can be added with a named button (pen-only use)",
    },
    Rule {
        screens: Screens::Named("imagination-pages"),
        expect: Expect::Node(&["Toolbar"], Name::Is("Page bar")),
        why: "the page controls under the canvas are a named toolbar",
    },
    Rule {
        screens: Screens::Named("imagination-pages"),
        expect: Expect::Node(&["Button"], Name::Is("Move page later")),
        why: "a page can be reordered with named buttons as well as by dragging",
    },
    Rule {
        screens: Screens::Named("imagination-groups"),
        expect: Expect::Node(&["Button"], Name::StartsWith("Group “")),
        why: "a layer group is a button named after the group, its size and state",
    },
    Rule {
        screens: Screens::Named("imagination-groups"),
        expect: Expect::Node(&["Button"], Name::Is("Ungroup (Ctrl+Shift+G)")),
        why: "a selected group can be ungrouped with a named button",
    },
    Rule {
        screens: Screens::Named("diff-drawing"),
        expect: Expect::Node(&["Region"], Name::StartsWith("Versions of the drawing ")),
        why: "a changed drawing shows as pictures in the diff pane",
    },
    Rule {
        screens: Screens::Named("diff-drawing"),
        expect: Expect::Node(&["Button"], Name::Is("Open in Imagination")),
        why: "a changed drawing opens in Imagination from the diff pane",
    },
];

// ------------------------------------------------------------------ the trees

/// One node of a tree, as the checks see it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Node {
    /// The AccessKit role (`Button`).
    pub role: String,
    /// The name (AccessKit label), empty without one.
    pub label: String,
    /// The node's children (dump ids).
    pub children: Vec<String>,
    /// Whether it takes a click (`Click` among its actions).
    pub clickable: bool,
    /// `size_of_set`.
    pub size_of_set: Option<u64>,
    /// `position_in_set` (0-based, as AccessKit counts).
    pub position_in_set: Option<u64>,
    /// `selected`.
    pub selected: Option<bool>,
    /// `level` (1 for the top of a tree).
    pub level: Option<u64>,
    /// `expanded`.
    pub expanded: Option<bool>,
    /// `value` (the text of a field or a label).
    pub value: Option<String>,
    /// The element id, in debug builds (for messages).
    pub element: Option<String>,
}

/// One screen's tree.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Tree {
    /// The root node's id.
    pub root: Option<String>,
    /// The node holding GPUI's keyboard focus.
    pub focus: Option<String>,
    /// The node reported as the active descendant of the focused one.
    pub active: Option<String>,
    /// The nodes by dump id.
    pub nodes: HashMap<String, Node>,
}

/// A dump: the screens in order.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Dump {
    /// `(name, tree)` per screen.
    pub screens: Vec<(String, Tree)>,
}

fn parse_error(text: String) -> gitaverse_kernel::AppError {
    xtask_error(ErrorCode::ParseError, "xtask.a11y.parse", text)
}

fn string(v: &Value) -> Option<String> {
    v.as_str().map(str::to_owned)
}

/// Reads one tree of GPUI's `debug_a11y_tree_json`.
fn parse_tree(v: &Value) -> Result<Tree> {
    let nodes = v
        .get("nodes")
        .and_then(Value::as_object)
        .ok_or_else(|| parse_error("a tree has no `nodes` object".to_owned()))?;
    let mut tree = Tree {
        root: v.get("root").and_then(string),
        focus: v.get("gpui_focus").and_then(string),
        active: v.get("active_descendant_focus").and_then(string),
        nodes: HashMap::with_capacity(nodes.len()),
    };
    for (id, n) in nodes {
        let aria = n
            .get("aria")
            .ok_or_else(|| parse_error(format!("node {id} has no `aria` object")))?;
        let node = Node {
            role: aria.get("role").and_then(string).unwrap_or_default(),
            label: aria.get("label").and_then(string).unwrap_or_default(),
            children: n
                .get("children")
                .and_then(Value::as_array)
                .map(|c| c.iter().filter_map(string).collect())
                .unwrap_or_default(),
            clickable: aria
                .get("on_action")
                .and_then(Value::as_array)
                .is_some_and(|a| a.iter().any(|x| x.as_str() == Some("Click"))),
            size_of_set: aria.get("size_of_set").and_then(Value::as_u64),
            position_in_set: aria.get("position_in_set").and_then(Value::as_u64),
            selected: aria.get("selected").and_then(Value::as_bool),
            level: aria.get("level").and_then(Value::as_u64),
            expanded: aria.get("expanded").and_then(Value::as_bool),
            value: aria.get("value").and_then(string),
            element: n.get("element_id").and_then(string),
        };
        tree.nodes.insert(id.clone(), node);
    }
    Ok(tree)
}

/// Reads a dump file's text.
///
/// # Errors
///
/// `ParseError` when the text is not JSON, not of [`FORMAT`], or a tree is malformed.
pub fn parse_dump(text: &str) -> Result<Dump> {
    let v: Value = serde_json::from_str(text).map_err(|e| parse_error(format!("not JSON: {e}")))?;
    let format = v.get("format").and_then(Value::as_str);
    if format != Some(FORMAT) {
        return Err(parse_error(format!(
            "not a {FORMAT} dump (format {format:?})"
        )));
    }
    let screens = v
        .get("screens")
        .and_then(Value::as_array)
        .ok_or_else(|| parse_error("no `screens` array".to_owned()))?;
    let mut dump = Dump::default();
    for s in screens {
        let name = s
            .get("name")
            .and_then(string)
            .ok_or_else(|| parse_error("a screen has no name".to_owned()))?;
        let tree = s
            .get("tree")
            .ok_or_else(|| parse_error(format!("screen {name} has no tree")))?;
        dump.screens.push((name, parse_tree(tree)?));
    }
    Ok(dump)
}

// ------------------------------------------------------------------ checking

/// A failed expectation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    /// The screen (or `dump` for a rule that matched no screen).
    pub screen: String,
    /// What is wrong.
    pub message: String,
    /// A known upstream gap ([`TEXT_INPUT_FOCUS_GAP`]): reported, but it does not fail the
    /// check.
    pub known_gap: bool,
}

/// The known gap of GPUI Kit 0.8.0's `Input`: its role and name sit on the frame element, which
/// tracks its own focus handle, while typing focuses the inner text element, which has no node.
/// While a text field has the focus, GPUI reports no focused node (`gpui_focus` is null) and a
/// screen reader stays on the window. A dialog whose focus is "nowhere" and that holds a text
/// field is taken to have its focus in that field.
pub const TEXT_INPUT_FOCUS_GAP: &str =
    "known gap: GPUI Kit's Input reports no focused node; see accessibility.md, Known gaps";

/// The roles of text fields.
const TEXT_INPUT_ROLES: [&str; 3] = ["TextInput", "MultilineTextInput", "SearchInput"];

/// How a node is shown in a message: role, name and element id.
fn describe(id: &str, node: &Node) -> String {
    let element = node
        .element
        .as_deref()
        .map(|e| format!(" {e}"))
        .unwrap_or_default();
    format!("{} {:?} (node {id}{element})", node.role, node.label)
}

/// Whether `id` is `ancestor` or below it.
fn is_within(tree: &Tree, parents: &HashMap<&str, &str>, id: &str, ancestor: &str) -> bool {
    let mut at = Some(id);
    let mut steps = 0;
    while let Some(node) = at {
        if node == ancestor {
            return true;
        }
        steps += 1;
        if steps > tree.nodes.len() {
            return false;
        }
        at = parents.get(node).copied();
    }
    false
}

/// Checks one tree against one expectation: its problems, and in `gaps` what it found of the
/// known gaps.
fn check_tree(tree: &Tree, expect: Expect, gaps: &mut Vec<String>) -> Vec<String> {
    let mut problems = Vec::new();
    let mut ids: Vec<&String> = tree.nodes.keys().collect();
    ids.sort();
    match expect {
        Expect::InteractiveNamed => {
            for id in ids {
                let node = &tree.nodes[id];
                let interactive = node.clickable || INTERACTIVE_ROLES.contains(&node.role.as_str());
                if interactive && node.label.trim().is_empty() {
                    problems.push(format!("unnamed {}", describe(id, node)));
                }
            }
        }
        Expect::Root(name) => {
            let root = tree.root.as_ref().and_then(|r| tree.nodes.get(r));
            match root {
                Some(node) if node.role == "Window" && node.label == name => {}
                Some(node) => problems.push(format!(
                    "the root is {}, not a Window named {name:?}",
                    describe(tree.root.as_deref().unwrap_or("?"), node)
                )),
                None => problems.push("the tree has no root".to_owned()),
            }
        }
        Expect::Node(roles, name) => {
            let found = tree
                .nodes
                .values()
                .any(|n| roles.contains(&n.role.as_str()) && name.matches(&n.label));
            if !found {
                problems.push(format!("no {} named {name:?}", roles.join(" or ")));
            }
        }
        Expect::Dialog => check_dialog(tree, &ids, &mut problems, gaps),
        Expect::VirtualList(name) => check_list(tree, name, &mut problems),
        Expect::VirtualTree(name) => check_virtual_tree(tree, name, &mut problems),
        Expect::NoValue(name) => check_no_value(tree, name, &mut problems),
        Expect::NoNode(name) => {
            for id in ids {
                let node = &tree.nodes[id];
                if name.matches(&node.label) {
                    problems.push(format!("{} is named {name:?}", describe(id, node)));
                }
            }
        }
    }
    problems
}

/// The `TreeItem` nodes below `id`, in tree order (a tree's rows may sit in unnamed groups).
fn tree_items<'a>(tree: &'a Tree, id: &str, out: &mut Vec<(&'a String, &'a Node)>, depth: usize) {
    let Some(node) = tree.nodes.get(id) else {
        return;
    };
    if depth > tree.nodes.len() {
        return;
    }
    for child in &node.children {
        if let Some((key, n)) = tree.nodes.get_key_value(child) {
            if n.role == "TreeItem" {
                out.push((key, n));
            }
            tree_items(tree, child, out, depth + 1);
        }
    }
}

fn check_virtual_tree(tree: &Tree, name: Name, problems: &mut Vec<String>) {
    let mut trees: Vec<(&String, &Node)> = tree
        .nodes
        .iter()
        .filter(|(_, n)| n.role == "Tree" && name.matches(&n.label))
        .collect();
    trees.sort_by_key(|(id, _)| *id);
    let Some((id, node)) = trees.first().copied() else {
        problems.push(format!("no Tree named {name:?}"));
        return;
    };
    if node.size_of_set.is_none() {
        problems.push(format!("{} reports no size of set", describe(id, node)));
    }
    let mut items = Vec::new();
    tree_items(tree, id, &mut items, 0);
    if items.is_empty() {
        problems.push(format!("{} has no items", describe(id, node)));
    }
    for (item_id, item) in &items {
        if item.label.trim().is_empty() {
            problems.push(format!("unnamed {}", describe(item_id, item)));
        }
        if item.level.is_none_or(|l| l < 1) {
            problems.push(format!("{} has no level", describe(item_id, item)));
        }
        match (item.position_in_set, item.size_of_set) {
            (Some(p), Some(size)) if p < size => {}
            (Some(p), Some(size)) => problems.push(format!(
                "{} is at position {p}, past its set size {size}",
                describe(item_id, item)
            )),
            _ => problems.push(format!(
                "{} has no position or set size",
                describe(item_id, item)
            )),
        }
    }
    let selected = items
        .iter()
        .filter(|(_, n)| n.selected == Some(true))
        .count();
    if selected > 1 {
        problems.push(format!(
            "{} has {selected} selected items",
            describe(id, node)
        ));
    }
    if let Some(active) = &tree.active
        && !tree.nodes.contains_key(active)
    {
        problems.push(format!(
            "the active descendant {active} is not a node of the tree"
        ));
    }
}

fn check_dialog(tree: &Tree, ids: &[&String], problems: &mut Vec<String>, gaps: &mut Vec<String>) {
    let dialogs: Vec<&String> = ids
        .iter()
        .copied()
        .filter(|id| matches!(tree.nodes[*id].role.as_str(), "Dialog" | "AlertDialog"))
        .collect();
    if dialogs.is_empty() {
        problems.push("no Dialog".to_owned());
        return;
    }
    let parents = parent_map(tree);
    for id in &dialogs {
        let node = &tree.nodes[*id];
        if node.label.trim().is_empty() {
            problems.push(format!("unnamed {}", describe(id, node)));
        }
    }
    let focused = tree.focus.as_deref().is_some_and(|focus| {
        dialogs
            .iter()
            .any(|dialog| is_within(tree, &parents, focus, dialog))
    });
    let field = || {
        tree.nodes.iter().find(|(id, n)| {
            TEXT_INPUT_ROLES.contains(&n.role.as_str())
                && dialogs
                    .iter()
                    .any(|dialog| is_within(tree, &parents, id, dialog))
        })
    };
    if !focused
        && tree.focus.is_none()
        && let Some((id, node)) = field()
    {
        gaps.push(format!(
            "the focus in {} is not reported",
            describe(id, node)
        ));
    } else if !focused {
        let at = tree
            .focus
            .as_deref()
            .and_then(|f| tree.nodes.get(f).map(|n| describe(f, n)))
            .unwrap_or_else(|| "nothing".to_owned());
        problems.push(format!("the focus is not in the dialog (it is on {at})"));
    }
}

/// The text-input roles (a masked field may report any of them).
const TEXT_INPUTS: [&str; 4] = [
    "TextInput",
    "PasswordInput",
    "SearchInput",
    "MultilineTextInput",
];

fn check_no_value(tree: &Tree, name: &str, problems: &mut Vec<String>) {
    let named: Vec<(&String, &Node)> = tree.nodes.iter().filter(|(_, n)| n.label == name).collect();
    if !named
        .iter()
        .any(|(_, n)| TEXT_INPUTS.contains(&n.role.as_str()))
    {
        problems.push(format!("no text input named {name:?}"));
    }
    for (id, n) in named {
        if n.value.as_deref().is_some_and(|v| !v.is_empty()) {
            problems.push(format!("{} exposes its value", describe(id, n)));
        }
    }
}

fn check_list(tree: &Tree, name: &str, problems: &mut Vec<String>) {
    let Some((id, list)) = tree
        .nodes
        .iter()
        .find(|(_, n)| matches!(n.role.as_str(), "List" | "ListBox") && n.label == name)
    else {
        problems.push(format!("no List named {name:?}"));
        return;
    };
    let Some(size) = list.size_of_set else {
        problems.push(format!("{} reports no size of set", describe(id, list)));
        return;
    };
    let items: Vec<(&String, &Node)> = list
        .children
        .iter()
        .filter_map(|c| tree.nodes.get(c).map(|n| (c, n)))
        .filter(|(_, n)| matches!(n.role.as_str(), "ListItem" | "ListBoxOption"))
        .collect();
    if items.is_empty() {
        problems.push(format!("{} has no items", describe(id, list)));
    }
    if u64::try_from(items.len()).unwrap_or(u64::MAX) > size {
        problems.push(format!(
            "{} has {} items but a size of set of {size}",
            describe(id, list),
            items.len()
        ));
    }
    let mut positions = HashSet::new();
    for (item_id, item) in &items {
        if item.label.trim().is_empty() {
            problems.push(format!("unnamed {}", describe(item_id, item)));
        }
        match item.position_in_set {
            None => problems.push(format!(
                "{} has no position in set",
                describe(item_id, item)
            )),
            Some(p) if p >= size => problems.push(format!(
                "{} is at position {p}, past the size of set {size}",
                describe(item_id, item)
            )),
            Some(p) => {
                if !positions.insert(p) {
                    problems.push(format!("{} repeats position {p}", describe(item_id, item)));
                }
            }
        }
    }
    let selected = items
        .iter()
        .filter(|(_, n)| n.selected == Some(true))
        .count();
    if selected > 1 {
        problems.push(format!(
            "{} has {selected} selected items",
            describe(id, list)
        ));
    }
}

fn parent_map(tree: &Tree) -> HashMap<&str, &str> {
    let mut parents = HashMap::new();
    for (id, node) in &tree.nodes {
        for child in &node.children {
            parents.insert(child.as_str(), id.as_str());
        }
    }
    parents
}

/// Checks `dump` against `rules`. A rule whose screens are all missing is a finding too, so a
/// dump that stopped early never passes.
pub fn check(dump: &Dump, rules: &[Rule]) -> Vec<Finding> {
    let names: Vec<&str> = dump.screens.iter().map(|(n, _)| n.as_str()).collect();
    let mut findings = Vec::new();
    for rule in rules {
        if !rule.screens.matches_any(&names) {
            findings.push(Finding {
                screen: "dump".to_owned(),
                message: format!("no screen for {:?} ({})", rule.screens, rule.why),
                known_gap: false,
            });
            continue;
        }
        for (name, tree) in &dump.screens {
            if !rule.screens.matches(name) {
                continue;
            }
            let mut gaps = Vec::new();
            for problem in check_tree(tree, rule.expect, &mut gaps) {
                findings.push(Finding {
                    screen: name.clone(),
                    message: format!("{problem} ({})", rule.why),
                    known_gap: false,
                });
            }
            for gap in gaps {
                findings.push(Finding {
                    screen: name.clone(),
                    message: format!("{gap} ({TEXT_INPUT_FOCUS_GAP})"),
                    known_gap: true,
                });
            }
        }
    }
    findings
}

// ------------------------------------------------------------------ running the app

/// The file `name` in one of `dirs`.
pub fn find_in(dirs: &[PathBuf], name: &str) -> Option<PathBuf> {
    dirs.iter().map(|d| d.join(name)).find(|p| p.is_file())
}

fn path_dirs() -> Vec<PathBuf> {
    std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default()
}

/// The programs the run needs: `(bus launcher, missing tools)`.
fn locate_tools() -> (Option<PathBuf>, Vec<&'static str>) {
    let path = path_dirs();
    let missing = ["dbus-run-session", "gdbus", "xvfb-run", "Xvfb", "xauth"]
        .into_iter()
        .filter(|tool| find_in(&path, tool).is_none())
        .collect();
    let dirs: Vec<PathBuf> = LAUNCHER_DIRS
        .iter()
        .map(PathBuf::from)
        .chain(path)
        .collect();
    (find_in(&dirs, "at-spi-bus-launcher"), missing)
}

/// The run's working directory under `target`, recreated empty, with its private home.
fn prepare_workdir(root: &Path) -> Result<PathBuf> {
    let dir = root.join("target").join("a11y");
    if dir.exists() {
        std::fs::remove_dir_all(&dir).map_err(|e| io_error(&e, "clear target/a11y"))?;
    }
    for sub in [
        "home/.config",
        "home/.cache",
        "home/.local/share",
        "home/.local/state",
        "runtime",
    ] {
        std::fs::create_dir_all(dir.join(sub))
            .map_err(|e| io_error(&e, "create the run's home"))?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(dir.join("runtime"), std::fs::Permissions::from_mode(0o700))
            .map_err(|e| io_error(&e, "protect the run's runtime directory"))?;
    }
    Ok(dir)
}

/// The environment of the isolated run: a private home and XDG directories, and nothing of the
/// user's display, session bus or accessibility bus.
pub fn isolated_env(dir: &Path) -> Vec<(&'static str, PathBuf)> {
    let home = dir.join("home");
    vec![
        ("HOME", home.clone()),
        ("XDG_CONFIG_HOME", home.join(".config")),
        ("XDG_CACHE_HOME", home.join(".cache")),
        ("XDG_DATA_HOME", home.join(".local/share")),
        ("XDG_STATE_HOME", home.join(".local/state")),
        ("XDG_RUNTIME_DIR", dir.join("runtime")),
    ]
}

/// Variables of the user's session the run must not see.
pub const CLEARED_ENV: [&str; 6] = [
    "DISPLAY",
    "WAYLAND_DISPLAY",
    "DBUS_SESSION_BUS_ADDRESS",
    "AT_SPI_BUS_ADDRESS",
    "XAUTHORITY",
    "GIT_CONFIG_GLOBAL",
];

fn build(root: &Path, release: bool) -> Result<PathBuf> {
    let mut cmd = Command::new(cargo_program());
    cmd.current_dir(root).args([
        "build",
        "-q",
        "-p",
        "gitaverse-desktop",
        "--bin",
        "gitaverse",
    ]);
    if release {
        cmd.arg("--release");
    }
    let status = cmd.status().map_err(|e| io_error(&e, "run cargo build"))?;
    if !status.success() {
        return Err(xtask_error(
            ErrorCode::Internal,
            "xtask.a11y.build",
            "cargo build -p gitaverse-desktop failed".to_owned(),
        ));
    }
    let profile = if release { "release" } else { "debug" };
    Ok(root.join("target").join(profile).join("gitaverse"))
}

/// Runs the app in the isolated session and returns the dump's path.
fn run_app(dir: &Path, launcher: &Path, app: &Path) -> Result<PathBuf> {
    let dump = dir.join("tree.json");
    let log = std::fs::File::create(dir.join("run.log"))
        .map_err(|e| io_error(&e, "create target/a11y/run.log"))?;
    let log_err = log
        .try_clone()
        .map_err(|e| io_error(&e, "open target/a11y/run.log"))?;
    let mut cmd = Command::new("dbus-run-session");
    cmd.args(["--", "sh", "-c", SESSION_SCRIPT, "check-a11y"])
        .arg(launcher)
        .arg(app)
        .arg(&dump)
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(log)
        .stderr(log_err)
        .env("GIT_CONFIG_NOSYSTEM", "1");
    for var in CLEARED_ENV {
        cmd.env_remove(var);
    }
    for (var, value) in isolated_env(dir) {
        cmd.env(var, value);
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| io_error(&e, "run dbus-run-session"))?;
    let started = Instant::now();
    let status = loop {
        if let Some(status) = child
            .try_wait()
            .map_err(|e| io_error(&e, "wait for the app"))?
        {
            break status;
        }
        if started.elapsed() > RUN_TIMEOUT {
            let _ = child.kill();
            let _ = child.wait();
            return Err(xtask_error(
                ErrorCode::Internal,
                "xtask.a11y.timeout",
                format!(
                    "the app did not finish within {} s (see target/a11y/run.log)",
                    RUN_TIMEOUT.as_secs()
                ),
            ));
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    if !status.success() || !dump.is_file() {
        return Err(xtask_error(
            ErrorCode::Internal,
            "xtask.a11y.run",
            format!("`gitaverse --dump-a11y` failed ({status}); see target/a11y/run.log"),
        ));
    }
    Ok(dump)
}

/// Builds the app, runs it in the isolated session and returns its dump.
fn dump_app(root: &Path, release: bool) -> Result<PathBuf> {
    if !cfg!(target_os = "linux") {
        return Err(xtask_error(
            ErrorCode::NotFound,
            "xtask.a11y.platform",
            "check-a11y runs on Linux (AT-SPI); use --dump <file> elsewhere".to_owned(),
        ));
    }
    let (launcher, mut missing) = locate_tools();
    if launcher.is_none() {
        missing.push("at-spi-bus-launcher");
    }
    let Some(launcher) = launcher.filter(|_| missing.is_empty()) else {
        return Err(xtask_error(
            ErrorCode::NotFound,
            "xtask.a11y.tools",
            format!(
                "missing {}; on Debian or Ubuntu: sudo apt install {APT_PACKAGES}",
                missing.join(", ")
            ),
        ));
    };
    let app = build(root, release)?;
    let dir = prepare_workdir(root)?;
    run_app(&dir, &launcher, &app)
}

/// `cargo xtask check-a11y [--release] [--dump <file>]`.
///
/// # Errors
///
/// `InvalidArgument` for unknown arguments, `NotFound` when a tool of the run is missing (or
/// not on Linux), `Internal` when the build or the run fails, `ParseError` for a malformed dump.
pub fn command(args: &mut Args, root: &Path, out: &mut dyn Write) -> Result<u8> {
    let release = args.flag("--release");
    let given = args.option("--dump")?;
    args.finish()?;
    let path = if let Some(file) = given {
        PathBuf::from(file)
    } else {
        dump_app(root, release)?
    };
    let dump = parse_dump(&read_text(&path)?)?;
    let findings = check(&dump, RULES);
    write_report(&path, &dump, &findings, out).map_err(|e| io_error(&e, "write the report"))?;
    Ok(u8::from(findings.iter().any(|f| !f.known_gap)))
}

fn write_report(
    path: &Path,
    dump: &Dump,
    findings: &[Finding],
    out: &mut dyn Write,
) -> std::io::Result<()> {
    let nodes: usize = dump.screens.iter().map(|(_, t)| t.nodes.len()).sum();
    let gaps = findings.iter().filter(|f| f.known_gap).count();
    writeln!(
        out,
        "check-a11y: {} screens, {nodes} nodes, {} rules, {} problems, {gaps} known gaps ({})",
        dump.screens.len(),
        RULES.len(),
        findings.len() - gaps,
        path.display()
    )?;
    for f in findings.iter().filter(|f| !f.known_gap) {
        writeln!(out, "  {}: {}", f.screen, f.message)?;
    }
    for f in findings.iter().filter(|f| f.known_gap) {
        writeln!(out, "  {} (known gap): {}", f.screen, f.message)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
