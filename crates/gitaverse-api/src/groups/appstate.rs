//! The app-state method group (port of `groups/appstate-methods.ts`): `appstate.get` and
//! `appstate.set` per key (recents, favourites, open tabs, per-repository UI state, and the Rust
//! additions: the window and the "What's new" record) and the
//! `appstate.changed` event.

use std::sync::Arc;

use gitaverse_application::{AppStateEvent, AppStateService, PerRepoUiStatePatch};
use gitaverse_kernel::Result;

use super::conversions::to_filters;
use crate::events::AppstateChanged;
use crate::method_group::{EventScope, MethodGroup};
use crate::methods::{AppstateGet, AppstateSet};
use crate::schemas::{
    AppstateChangedPayload, AppstateGetParams, AppstateGetResult, AppstateSetParams, FavouritesOp,
    PerRepoUiStateDto, RecentsOp,
};

/// Names of the app-state group's methods, in TS order (TS `appStateMethodNames`).
pub const APPSTATE_METHOD_NAMES: &[&str] = &["appstate.get", "appstate.set"];

/// Names of the app-state group's events.
pub const APPSTATE_EVENT_NAMES: &[&str] = &["appstate.changed"];

/// Collaborators of [`app_state_methods`] (TS `AppStateDeps`).
#[derive(Clone)]
pub struct AppStateDeps {
    /// The app-state service (writes go through it, and it validates).
    pub app_state: Arc<AppStateService>,
}

impl std::fmt::Debug for AppStateDeps {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AppStateDeps").finish_non_exhaustive()
    }
}

fn get(app_state: &AppStateService, p: &AppstateGetParams) -> Result<AppstateGetResult> {
    Ok(match p {
        AppstateGetParams::Recents {} => AppstateGetResult::Recents {
            value: app_state.recents().list(),
        },
        AppstateGetParams::Favourites {} => AppstateGetResult::Favourites {
            value: app_state.favourites().list(),
        },
        AppstateGetParams::Tabs {} => AppstateGetResult::Tabs {
            value: app_state.tabs().list(),
            active: app_state
                .tabs()
                .active()
                .map(|a| u64::try_from(a).unwrap_or(u64::MAX)),
        },
        AppstateGetParams::Window {} => {
            let (geometry, layout) = app_state.window().get();
            AppstateGetResult::Window { geometry, layout }
        }
        // Fails while the stored record is blocked (written by a newer build): "nothing
        // recorded" would be wrong there.
        AppstateGetParams::WhatsNew {} => AppstateGetResult::WhatsNew {
            value: app_state.whats_new().get()?,
        },
        AppstateGetParams::RepoUi { repo_key } => AppstateGetResult::RepoUi {
            repo_key: repo_key.clone(),
            value: PerRepoUiStateDto::from(&app_state.repo_ui().get(repo_key)),
        },
    })
}

async fn set(
    app_state: &AppStateService,
    p: AppstateSetParams,
    o: &gitaverse_kernel::CallOptions,
) -> Result<()> {
    match p {
        AppstateSetParams::Recents { op, path, alias } => match op {
            RecentsOp::Touch => app_state.recents().touch(&path, alias.as_deref(), o).await,
            RecentsOp::Remove => app_state.recents().remove(&path, o).await,
            RecentsOp::MarkMissing => app_state.recents().mark_missing(&path, o).await,
        },
        AppstateSetParams::Favourites { op, path } => match op {
            FavouritesOp::Add => app_state.favourites().add(&path, o).await,
            FavouritesOp::Remove => app_state.favourites().remove(&path, o).await,
        },
        AppstateSetParams::Tabs {
            tabs, active: None, ..
        } => app_state.tabs().set(&tabs, o).await,
        AppstateSetParams::Tabs {
            tabs,
            active: Some(active),
            ..
        } => {
            let active = usize::try_from(active).unwrap_or(usize::MAX);
            app_state
                .tabs()
                .set_with_active(&tabs, Some(active), o)
                .await
        }
        AppstateSetParams::Window {
            geometry, layout, ..
        } => app_state.window().set(geometry.as_ref(), &layout, o).await,
        AppstateSetParams::WhatsNew { value, .. } => app_state.whats_new().record(&value, o).await,
        AppstateSetParams::RepoUi {
            repo_key, patch, ..
        } => {
            let filters = match &patch.filters {
                Some(f) => Some(to_filters(Some(f))?),
                None => None,
            };
            let patch = PerRepoUiStatePatch {
                graph_columns: patch.graph_columns,
                hidden_refs: patch.hidden_refs,
                soloed_refs: patch.soloed_refs,
                filters,
                initial_commit_limit: patch.initial_commit_limit,
            };
            app_state.repo_ui().update(&repo_key, &patch, o).await
        }
    }
}

/// The app-state method group (TS `appStateMethods`).
pub fn app_state_methods(deps: AppStateDeps) -> MethodGroup {
    let AppStateDeps { app_state } = deps;
    let for_get = Arc::clone(&app_state);
    let for_set = Arc::clone(&app_state);
    MethodGroup::builder("appstate")
        .method::<AppstateGet, _, _>(move |_ctx, p| {
            let result = get(&for_get, &p);
            async move { result }
        })
        .method::<AppstateSet, _, _>(move |ctx, p| {
            let app_state = Arc::clone(&for_set);
            async move { set(&app_state, p, ctx.options()).await }
        })
        .event::<AppstateChanged>()
        .on_start(move |sink| {
            app_state.events().on(move |e| {
                let AppStateEvent::Changed { keys } = e;
                sink.emit::<AppstateChanged>(
                    AppstateChangedPayload { keys: keys.clone() },
                    EventScope::all(),
                );
            })
        })
        .build()
}
