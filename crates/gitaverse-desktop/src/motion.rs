//! Reduced motion for the whole app (Rust addition; ui-spec.md section 15.7): whether the
//! system asks for it.
//!
//! GPUI has a switch for it (`App::reduce_motion`) that its own animations obey (the graph's
//! halo and tooltip, the progress bar, Imagination's page turn), but neither GPUI nor its
//! platform crates read the system's setting. The window does ([`DesktopWindow`]): when it is
//! created and every time it becomes active it asks [`reduce_motion_setting`], and an answer
//! that differs from the last one sets GPUI's switch and the store's
//! (`AppStore::set_reduce_motion`), which Architecture's view model follows.
//!
//! Where the answer comes from is the app's [`MotionSource`], set by [`crate::run`]: the
//! environment switch [`REDUCE_MOTION_ENV`](crate::REDUCE_MOTION_ENV) when it is set (tests,
//! demos and screenshots), else the system: on macOS the workspace's "reduce motion" display
//! option, on Linux the settings portal's `reduced-motion`. Without a source (the window tests)
//! nothing is asked and nothing changes.
//!
//! [`DesktopWindow`]: crate::DesktopWindow

use gpui::{App, Global, Task};

/// Where the window reads whether to reduce motion; a GPUI global set once by
/// [`crate::run`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MotionSource {
    /// The environment decided: reduced motion when `true`.
    Fixed(bool),
    /// Ask the system ([`system_reduce_motion`]).
    System,
}

impl Global for MotionSource {}

impl MotionSource {
    /// The source for the environment's answer ([`crate::reduce_motion_env`]): that answer when
    /// there is one, else the system.
    pub(crate) fn from_env(answer: Option<bool>) -> Self {
        answer.map_or(Self::System, Self::Fixed)
    }
}

/// Makes `source` the app's answer to "reduce motion?" (before the window opens).
pub(crate) fn set_motion_source(cx: &mut App, source: MotionSource) {
    cx.set_global(source);
}

/// Whether to reduce motion, by the app's [`MotionSource`]: `None` when there is no source or
/// the system cannot tell.
pub(crate) fn reduce_motion_setting(cx: &App) -> Task<Option<bool>> {
    match cx.try_global::<MotionSource>() {
        None => Task::ready(None),
        Some(MotionSource::Fixed(on)) => Task::ready(Some(*on)),
        Some(MotionSource::System) => system_reduce_motion(cx),
    }
}

/// What the system asks for: `Some(true)` for reduced motion, `None` when it cannot be known
/// (no settings portal, an old portal, a platform without the setting).
pub fn system_reduce_motion(cx: &App) -> Task<Option<bool>> {
    #[cfg(target_os = "macos")]
    {
        let _ = cx;
        Task::ready(Some(macos::reduce_motion()))
    }
    #[cfg(target_os = "linux")]
    {
        cx.spawn(async |_| linux::reduce_motion().await)
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = cx;
        Task::ready(None)
    }
}

/// macOS: the workspace's "reduce motion" display option (System Settings, Accessibility,
/// Display).
#[cfg(target_os = "macos")]
mod macos {
    use objc2_app_kit::NSWorkspace;

    /// `NSWorkspace.shared.accessibilityDisplayShouldReduceMotion` (always known on macOS).
    pub(super) fn reduce_motion() -> bool {
        NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion()
    }
}

/// Linux: the settings portal (`org.freedesktop.portal.Settings`, the appearance namespace's
/// `reduced-motion`), asked in a task as `host.rs` asks the file chooser. An error (no portal,
/// an old portal without the key) is `None`.
#[cfg(target_os = "linux")]
mod linux {
    use ashpd::desktop::settings::{ReducedMotion, Settings};

    /// The portal's answer.
    pub(super) async fn reduce_motion() -> Option<bool> {
        let answer = match Settings::new().await {
            Ok(settings) => settings.reduced_motion().await,
            Err(e) => Err(e),
        };
        match answer {
            Ok(motion) => Some(motion == ReducedMotion::ReducedMotion),
            Err(e) => {
                tracing::debug!(error = %e, "desktop.motion.portalFailed");
                None
            }
        }
    }
}
