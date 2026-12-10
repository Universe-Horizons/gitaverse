//! Gitaverse desktop app on GPUI.
//!
//! Port of `apps/desktop/src/App.tsx` and `main.tsx` (the window grid, theme, global keyboard,
//! drag and drop of folders, overlays) and `apps/desktop/electron/main.ts` (window, core
//! lifecycle, folder picker, command-line paths, terminal), rust-port-plan.md §2, wave 6. The
//! Electron security layer (sandbox, CSP, IPC allowlist, preload) has no counterpart: the core
//! runs in process (ADR-0004).
//!
//! | TypeScript | Rust |
//! |---|---|
//! | `src/main.tsx` (fonts, styles, `StoreProvider`), `electron/main.ts` (`app.whenReady`, `createWindow`, `window-all-closed`, `before-quit`) | [`run`], [`init`]: the window, the store, the core's lifecycle |
//! | `electron/main.ts` `ensureService` (`createCore`, the forwarded events) | [`run`] starts the core on GPUI's background executor ([`background_spawner`]) and attaches it to `gitaverse_ui_repo::RepoBridge` |
//! | `electron/main.ts` `launchPaths` (`process.argv`) | [`LaunchOptions`] |
//! | `electron/main.ts` `pickFolder` (`dialog.showOpenDialog`), `openTerminal` | [`DesktopHost`] (the bridge's [`WindowHost`](gitaverse_ui_repo::WindowHost)), [`serve_host_requests`] |
//! | `src/App.tsx` | [`DesktopWindow`] |
//! | `src/state/keyboard.ts` dispatch (`window.addEventListener('keydown')`) | [`DesktopWindow`]'s key handler calling `gitaverse_ui_model::handle_key`; the window actions in [`keys`] |
//! | the browser's local time zone (TS `Date`) | [`local_utc_offset_minutes`] |
//! | (new) the system's reduced-motion setting (CSS `prefers-reduced-motion`) | [`system_reduce_motion`], [`REDUCE_MOTION_ENV`]; the window sets GPUI's and the store's switch |
//! | (new) the release notes (`whats-new.md`, `include_str!`) and the commit (`build.rs`) built in for "What's new" (F-148) | [`build_info`] |
//! | `electron/preload.ts`, `electron/build.mjs`, `shared/bridge.ts` channels, `index.html`, `vite.config.ts` | dropped (no renderer process, no IPC, no bundler) |
//!
//! **The executor.** GPUI owns the executors. The core (`gitaverse_host::create_core`) and the
//! store receive a spawner over `cx.background_executor()` ([`background_spawner`]); views spawn
//! foreground work with `cx.spawn` (rust-coding-standards.md §15.4).
//!
//! **One store per window.** The window has one `gitaverse_ui_model::AppStore`; each tab's
//! state (the demo, a real repository, the start screen) is kept by the store while the tab is
//! in the background and restored when it is shown again (TS `AppStore` per-tab slices), so the
//! title bar, the palette and the keyboard see every tab.

mod a11y_dump;
mod app;
pub mod build_info;
pub mod gpu_env;
mod host;
pub mod keys;
mod launch;
mod memory_script;
mod motion;
pub mod panic_hook;
mod session_window;
mod terminal;
mod tz;
mod window;

pub use crate::app::{RunOutcome, WINDOW_MIN_SIZE, WINDOW_SIZE, background_spawner, init, run};
pub use crate::host::{
    DesktopHost, HostRequest, NO_TERMINAL, PICK_FOLDER_TITLE, serve_host_requests,
};
pub use crate::launch::{
    HISTORY_LIMIT_ENV, LaunchOptions, MemoryKnobs, MemoryScript, NO_RESTORE_ENV, REDUCE_MOTION_ENV,
    SCRIPT_ENV, SYNC_ENV, reduce_motion_env,
};
pub use crate::motion::system_reduce_motion;
pub use crate::session_window::{DisplayInfo, restore_bounds};
pub use crate::tz::local_utc_offset_minutes;
pub use crate::window::{DesktopWindow, KEY_CONTEXT};
