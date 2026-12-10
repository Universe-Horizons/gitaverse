//! Gitaverse `productivity` method group (layer L5): the port of `packages/api-productivity`
//! (`@gitaverse/api-productivity`, module M-48), the 0.6 functionality: blame (F-034), the
//! command palette's search and the author filter (F-134, F-013), settings, keybindings and
//! themes, profiles (F-141), workspaces with bulk actions, the inbox and the WIP view
//! (F-029, F-030, F-126, F-127), working files for the built-in editor (F-144), the integrated
//! terminal (F-145) and notifications (F-146); and, as a Rust addition, the repositories in a
//! folder (F-195: `folders.scan`, `folders.repos` and the `folders.scanProgress` event).
//!
//! Rules: rust-coding-standards.md §14. The group depends only on `gitaverse-api` and the
//! application layer, never on another group.
//!
//! # Shape
//!
//! | TypeScript | Rust |
//! |---|---|
//! | `productivityMethods(deps)`, `ProductivityDeps`, `ProductivityServices` | [`productivity_methods`], [`ProductivityDeps`], [`ProductivityServices`] |
//! | `productivityMethodNames`, `productivityEventNames` | [`PRODUCTIVITY_METHOD_NAMES`], [`PRODUCTIVITY_EVENT_NAMES`] |
//! | `bridgeEvents` | [`bridge_events`] |
//! | `BlameApiPort` | [`BlameApiPort`] (the engine's `BlamePort`, which moved to `gitaverse-ports`) |
//! | `Pick<…>` service members | the services themselves, or the traits [`ProductivityFiles`], [`ProductivityInbox`], [`ProductivityWip`], [`ProductivitySessions`]; [`ProductivityFolders`] for the Rust addition `folders.*` |
//! | `productivityDto`, `redactedText`, `toBytes`, `fromBytes` | the [`dto`] module |
//! | `productivitySchemas`, `ProductivityMethods`, `ProductivityEvents` | the serde types at the root, the markers of [`methods`] and [`events`] |
//! | `hasControl`, `repoIdParam`, `defaultBlameLines`, `maxBlameLines`, `maxFileTextChars`, `maxTerminalWriteBytes` | [`has_control`], [`repo_id_param`], [`DEFAULT_BLAME_LINES`], [`MAX_BLAME_LINES`], [`MAX_FILE_TEXT_CHARS`], [`MAX_TERMINAL_WRITE_BYTES`] |
//!
//! Deviations from the plan's interface sketch, as in TS:
//!
//! 1. `productivity_methods(deps)` takes the services and the session registry. Every service
//!    is optional; a missing one makes its methods answer `Unsupported`.
//! 2. `blame.file` collects the streamed hunks (file order, every line once) and cuts the list
//!    at `maxLines` (default 100 000) on a hunk boundary with `truncated: true`; `lines: false`
//!    leaves the line texts out.
//! 3. Method names are grouped by feature (`blame.*`, `search.*`, ...), not by one prefix.
//! 4. Terminal output is binary on the wire: `terminal.data { repoId, id, data, offset }` is
//!    UTF-8 bytes, `offset` counts UTF-16 code units produced before the chunk, so a client
//!    joins `terminal.replay` and live events without a gap. `terminal.write` takes text or
//!    bytes; bytes are decoded with one streaming decoder per terminal. Terminal events go to
//!    the connections watching the terminal's repository; output is never logged.
//! 5. Settings, profile, workspace and notification events go to every connection; a settings
//!    change of an open repository carries its `repoId`.
//! 6. Settings are addressed by the catalogue's dotted keys with free-form values (the service
//!    validates them); a repository scope is a `repoId` mapped to the repository's path.
//! 7. Profiles never carry credentials; the DTO has `tabCount` instead of the tabs.
//! 8. `notifications.notify` answers whether the notification was delivered or why not;
//!    delivery itself is the `notification.delivered` event.
//! 9. `files.write` is the undoable `file.write` command; the request's correlation id is the
//!    operation id, so `commands.cancel` reaches it.
//! 10. Rust addition (F-195): `folders.scan` scans a folder for repositories and, when the
//!     request carries a `scanId`, reports its progress as `folders.scanProgress` events (one
//!     per progress report of the scan, to every connection); `folders.repos` reads the branch,
//!     changes and last commit of up to 64 of them, with one failure per path.
//!
//! Deviations from TypeScript are listed in this crate's `PARITY.md`.

pub mod dto;
pub mod events;
mod group;
mod intern;
pub mod methods;
mod schemas;
mod utf8;

pub use group::{
    BlameApiPort, PRODUCTIVITY_EVENT_NAMES, PRODUCTIVITY_METHOD_NAMES, ProductivityDeps,
    ProductivityFiles, ProductivityFolders, ProductivityInbox, ProductivityServices,
    ProductivitySessions, ProductivityWip, bridge_events, productivity_methods,
};
pub use schemas::*;
