//! The active profile (Rust addition, F-141): loading it for the title bar, the profile editor
//! ([`Modal::Profile`]) and saving its draft. Saving writes the global git config when the
//! profile's sync is on; nothing here passes an identity to a commit. Identity values are never
//! logged.

use gitaverse_kernel::BoxFuture;

use super::AppStore;
use crate::profile::{ProfileEdit, ProfileSaveError, ProfileView, check_profile_edit};
use crate::state::{Modal, ToastOptions};

fn ready() -> BoxFuture<'static, ()> {
    Box::pin(std::future::ready(()))
}

/// The toast after a save.
pub(crate) const SAVED: &str = "Profile saved";
/// The toast after a save that wrote the global git config.
pub(crate) const SAVED_SYNCED: &str = "Profile saved and written to your global git config";
/// The toast after a synced save when the global git config, read again, still has another name
/// or email: a file it includes (`include`/`includeIf`) sets them after the `[user]` section
/// Gitaverse wrote, and git uses the last value.
pub(crate) const SAVED_OVERRIDDEN: &str = "Profile saved, but a file included from your global \
git config sets a different name or email, so git keeps using that one.";
/// The toast of the profile button without a backend.
pub(crate) const NO_PROFILE_IN_DEMO: &str = "Your profile isn't available in the demo.";

/// After a synced save: the global config, read again, has a name or email (so it was read)
/// and they are not the ones just written.
fn overridden(v: &ProfileView) -> bool {
    let g = &v.global;
    (g.name.is_some() || g.email.is_some())
        && (g.name != v.identity.name || g.email != v.identity.email)
}

impl AppStore {
    /// Reads the active profile into `s.profile.view` (or its error into
    /// `s.profile.load_error`): at startup and whenever a profile changes
    /// ([`BridgeEvent::ProfileChanged`](crate::BridgeEvent::ProfileChanged)). The answer is
    /// dropped when a save started or succeeded meanwhile: it may predate the saved profile.
    pub fn load_profile(&self) -> BoxFuture<'static, ()> {
        let Some(bridge) = self.deps.bridge.clone() else {
            return ready();
        };
        let generation = self.inner().profile_generation;
        let pending = bridge.profile(self.call_options());
        let me = self.me.clone();
        Box::pin(async move {
            let result = pending.await;
            let Some(store) = me.upgrade() else { return };
            store.update_with_inner(|s, inner| {
                if inner.profile_generation != generation {
                    return false;
                }
                let p = &mut s.profile;
                match result {
                    Ok(view) => {
                        if p.view.as_ref() == Some(&view) && p.load_error.is_none() {
                            return false;
                        }
                        p.view = Some(view);
                        p.load_error = None;
                    }
                    Err(e) => {
                        tracing::debug!(code = %e.code, "ui.store.profileLoadFailed");
                        p.load_error = Some(e.message);
                    }
                }
                true
            });
        })
    }

    /// Opens "Profile and git identity" (the title bar's profile button): reloads the profile
    /// and, for a real repository, reads the identity its own config sets. Without a backend
    /// (the demo) it only says that there is no profile.
    pub fn open_profile_editor(&self) {
        let Some(bridge) = self.deps.bridge.clone() else {
            self.toast(NO_PROFILE_IN_DEMO, ToastOptions::with_icon("info"));
            return;
        };
        let real = self.real();
        self.set(|s| {
            s.profile.error = None;
            s.profile.repo_override = None;
            s.modal = Some(Modal::Profile);
        });
        self.spawn(self.load_profile());
        let Some(real) = real else { return };
        let pending = bridge.repo_identity_override(real.repo_id.clone(), self.call_options());
        let me = self.me.clone();
        self.spawn(async move {
            let result = pending.await;
            let Some(store) = me.upgrade() else { return };
            match result {
                Ok(found) => {
                    store.update(|s| {
                        // Only for the repository the editor was opened in.
                        let same = s
                            .active_tab()
                            .and_then(|t| t.repo_id.as_deref())
                            .is_some_and(|id| id == real.repo_id);
                        if !same || s.profile.repo_override == found {
                            return false;
                        }
                        s.profile.repo_override = found;
                        true
                    });
                }
                Err(e) => tracing::debug!(code = %e.code, "ui.store.repoIdentityFailed"),
            }
        });
    }

    /// Saves the editor's draft to the active profile. The client-side check runs first (its
    /// finding is shown at its field and nothing is sent); on success the editor closes and a
    /// toast confirms, on failure the editor stays open with the error at its field. Not
    /// undoable: a profile is not repository state.
    pub fn save_profile(&self, edit: ProfileEdit) {
        let s = self.state();
        if s.profile.saving {
            return;
        }
        if let Some(e) = check_profile_edit(&edit) {
            self.set(|s| s.profile.error = Some(e));
            return;
        }
        let (Some(bridge), Some(id)) = (
            self.deps.bridge.clone(),
            s.profile.view.as_ref().map(|v| v.id.clone()),
        ) else {
            self.set(|s| {
                s.profile.error = Some(ProfileSaveError {
                    field: None,
                    message: "Your profile hasn't loaded yet.".to_owned(),
                });
            });
            return;
        };
        self.update_with_inner(|s, inner| {
            inner.profile_generation += 1;
            s.profile.saving = true;
            s.profile.error = None;
            true
        });
        let pending = bridge.save_profile(id, edit, self.call_options());
        let me = self.me.clone();
        self.spawn(async move {
            let result = pending.await;
            let Some(store) = me.upgrade() else { return };
            match result {
                Ok(view) => {
                    let toast = if !view.gitconfig_sync {
                        (SAVED, "check_circle")
                    } else if overridden(&view) {
                        (SAVED_OVERRIDDEN, "warning")
                    } else {
                        (SAVED_SYNCED, "check_circle")
                    };
                    store.update_with_inner(|s, inner| {
                        inner.profile_generation += 1;
                        s.profile.view = Some(view);
                        s.profile.load_error = None;
                        s.profile.saving = false;
                        s.profile.error = None;
                        if s.modal == Some(Modal::Profile) {
                            s.modal = None;
                        }
                        true
                    });
                    store.toast(toast.0, ToastOptions::with_icon(toast.1));
                }
                Err(e) => store.set(|s| {
                    s.profile.saving = false;
                    s.profile.error = Some(e);
                }),
            }
        });
    }

    /// Closes the profile editor and discards its draft and error (Escape, Cancel, a click on
    /// the backdrop).
    pub fn close_profile_editor(&self) {
        self.update(|s| {
            let open = s.modal == Some(Modal::Profile);
            if !open && s.profile.error.is_none() {
                return false;
            }
            if open {
                s.modal = None;
            }
            s.profile.error = None;
            true
        });
    }
}
