//! The active profile (Rust addition, F-141): loading it for the title bar, the profile editor
//! ([`Modal::Profile`]) and saving its draft. Saving writes the global git config when the
//! profile's sync is on; nothing here passes an identity to a commit. Identity values are never
//! logged.
//!
//! The editor's SSH key ([`ProfileSshState`]): the keys of `~/.ssh` for its list, the file
//! picker of each half (Browse…), filling in the other half from the file next to the chosen
//! one, and the file checks, as notes after each pick and as blocking errors on Save. Key paths
//! are never logged; file content never reaches the window.

use gitaverse_kernel::BoxFuture;

use super::AppStore;
use crate::bridge::FilePickFilter;
use crate::bridge::FilePickRequest;
use crate::profile::{
    PICK_FILE_ACCEPT, ProfileEdit, ProfileField, ProfileSaveError, ProfileSshState, ProfileView,
    SigningChoice, SshFieldNote, SshKeyDraft, SshKeyFileKind, SshKeyFiles, SshKeyRole,
    check_profile_edit, file_note, file_problem, filled_note, pair_problem, pick_file_title,
};
use crate::state::{AppState, Modal, ToastOptions};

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
/// The toast of Browse… without a backend.
pub(crate) const NO_FILE_PICKER: &str = "Choosing a key file needs the desktop app.";

/// The note under a field whose Browse… could not open a picker (the reason goes to the log,
/// as its code only).
pub(crate) const NO_PICKER_NOTE: &str =
    "Gitaverse could not open a file picker on this desktop. Type the path instead.";

/// The file types the picker of the half `role` offers: for the public key, `.pub` files
/// first, then every file; for the private key (no usual extension), none.
fn pick_filters(role: SshKeyRole) -> Vec<FilePickFilter> {
    match role {
        SshKeyRole::Private => Vec::new(),
        SshKeyRole::Public => vec![
            FilePickFilter {
                name: "SSH public keys (.pub)".to_owned(),
                patterns: vec!["*.pub".to_owned()],
            },
            FilePickFilter {
                name: "All files".to_owned(),
                patterns: vec!["*".to_owned()],
            },
        ],
    }
}

/// Replaces a `~` path in the half `role` with the full path its check resolved, so the key
/// list and the line under "Signing key" compare full paths (save writes full paths too).
fn resolve_tilde(ssh: &mut ProfileSshState, role: SshKeyRole, files: &SshKeyFiles) {
    let Some(c) = files.check(role) else { return };
    if matches!(
        c.kind,
        SshKeyFileKind::NotAbsolute | SshKeyFileKind::PublicKeyLine
    ) {
        return;
    }
    let value = ssh.draft.path(role).trim();
    if value.starts_with('~') && c.path != value {
        c.path.clone_into(ssh.draft.path_mut(role));
    }
}

/// `Some(value)` for a non-blank value, trimmed.
fn non_blank(value: &str) -> Option<String> {
    let t = value.trim();
    (!t.is_empty()).then(|| t.to_owned())
}

/// The profile editor is open.
fn editing(s: &AppState) -> bool {
    s.modal == Some(Modal::Profile)
}

/// Fills the half `role.other()` of `ssh` from the file next to `role`, when that field is
/// empty or still holds the value Gitaverse filled in before; an old filled value with no file
/// next to the new one is cleared. Reports whether the field changed.
fn fill_other(ssh: &mut ProfileSshState, role: SshKeyRole, files: &SshKeyFiles) -> bool {
    let other = role.other();
    let ours = ssh.draft.auto_filled == Some(other);
    if !ssh.draft.path(other).trim().is_empty() && !ours {
        return false;
    }
    match files.sibling_of(role) {
        Some(sibling) => {
            sibling.clone_into(ssh.draft.path_mut(other));
            ssh.draft.auto_filled = Some(other);
            *ssh.note_mut(other) = Some(filled_note(other));
            true
        }
        None if ours => {
            ssh.draft.path_mut(other).clear();
            ssh.draft.auto_filled = None;
            *ssh.note_mut(other) = None;
            true
        }
        None => false,
    }
}

/// The notes of a check of both halves: each half's problem or status, and under the public
/// key a pair of different keys.
fn write_notes(ssh: &mut ProfileSshState, files: &SshKeyFiles) {
    for role in [SshKeyRole::Private, SshKeyRole::Public] {
        *ssh.note_mut(role) = files.check(role).and_then(|c| file_note(role, c));
    }
    let pair_ok = files
        .public_key
        .as_ref()
        .is_none_or(|c| file_problem(SshKeyRole::Public, c).is_none());
    if pair_ok && let Some((_, message)) = pair_problem(files) {
        ssh.public_note = Some(SshFieldNote::problem(message));
    }
}

/// The first problem of a check, as a save error at its field: the private key, the public
/// key, then the pair.
fn first_problem(files: &SshKeyFiles) -> Option<ProfileSaveError> {
    [SshKeyRole::Private, SshKeyRole::Public]
        .into_iter()
        .find_map(|role| {
            let c = files.check(role)?;
            file_problem(role, c).map(|m| ProfileSaveError::at(role.field(), m))
        })
        .or_else(|| pair_problem(files).map(|(f, m)| ProfileSaveError::at(f, m)))
}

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
                        // The editor's SSH fields follow the profile until the user changes them.
                        if s.modal == Some(Modal::Profile) && !p.ssh.draft.touched {
                            p.ssh.draft = SshKeyDraft::from_view(&view);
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
            let seq = s.profile.ssh.check_seq + 1;
            s.profile.ssh = ProfileSshState {
                draft: s
                    .profile
                    .view
                    .as_ref()
                    .map(SshKeyDraft::from_view)
                    .unwrap_or_default(),
                check_seq: seq,
                ..ProfileSshState::default()
            };
            s.modal = Some(Modal::Profile);
        });
        self.spawn(self.load_profile());
        self.spawn(self.load_ssh_keys());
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
        let private = non_blank(&edit.ssh_private_key);
        let public = non_blank(&edit.ssh_public_key);
        let check = (private.is_some() || public.is_some()).then(|| {
            bridge.inspect_ssh_key_files(private.clone(), public.clone(), self.call_options())
        });
        let opts = self.call_options();
        let me = self.me.clone();
        self.spawn(async move {
            let mut edit = edit;
            if let Some(check) = check {
                match check.await {
                    Ok(files) => {
                        // A key that signs nothing (signing None or GPG) never blocks a save:
                        // a moved key file must not keep the user from changing their name.
                        let blocking = edit.signing == SigningChoice::SshKey;
                        if let Some(problem) = first_problem(&files).filter(|_| blocking) {
                            let Some(store) = me.upgrade() else { return };
                            store.set(|s| {
                                s.profile.saving = false;
                                s.profile.error = Some(problem);
                            });
                            return;
                        }
                        // Saved as absolute paths, so git never depends on `~` expansion.
                        if let Some(c) = &files.private_key {
                            edit.ssh_private_key.clone_from(&c.path);
                        }
                        if let Some(c) = &files.public_key {
                            edit.ssh_public_key.clone_from(&c.path);
                        }
                    }
                    // No core to ask: the core checks the shape again on save.
                    Err(e) => tracing::debug!(code = %e.code, "ui.store.sshKeyCheckFailed"),
                }
            }
            let result = bridge.save_profile(id, edit, opts).await;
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
            s.profile.ssh.private_note = None;
            s.profile.ssh.public_note = None;
            s.profile.ssh.browsing = None;
            s.profile.ssh.check_seq += 1;
            true
        });
    }

    /// Lists the keys of `~/.ssh` for the editor's key list, then fills in the missing half of
    /// the profile's key from the file next to the other ([`complete_pair`](Self::complete_pair)).
    pub fn load_ssh_keys(&self) -> BoxFuture<'static, ()> {
        let Some(bridge) = self.deps.bridge.clone() else {
            return ready();
        };
        let pending = bridge.ssh_keys(self.call_options());
        let me = self.me.clone();
        Box::pin(async move {
            let result = pending.await;
            let Some(store) = me.upgrade() else { return };
            store.update(|s| {
                if !editing(s) {
                    return false;
                }
                let ssh = &mut s.profile.ssh;
                match result {
                    Ok(keys) => {
                        ssh.keys = Some(keys);
                        ssh.keys_error = None;
                    }
                    Err(e) => {
                        tracing::debug!(code = %e.code, "ui.store.sshKeysFailed");
                        ssh.keys = Some(Vec::new());
                        ssh.keys_error = Some(e.message);
                    }
                }
                true
            });
            store.complete_pair();
        })
    }

    /// Checks the saved SSH key when the editor opens. When only one half is set, fills in the
    /// other from the file next to it (`id_ed25519` and `id_ed25519.pub`), still editable:
    /// profiles saved before the two halves were separate name only one of them. When both are
    /// set, writes their notes, so a moved or mismatched key shows before Save. A `~` path is
    /// replaced with its full path.
    pub fn complete_pair(&self) {
        let Some(bridge) = self.deps.bridge.clone() else {
            return;
        };
        let mut start = None;
        self.update(|s| {
            if !editing(s) {
                return false;
            }
            let ssh = &mut s.profile.ssh;
            let private = non_blank(&ssh.draft.private_key);
            let public = non_blank(&ssh.draft.public_key);
            let role = match (&private, &public) {
                (Some(_), None) => Some(SshKeyRole::Private),
                (None, Some(_)) => Some(SshKeyRole::Public),
                (Some(_), Some(_)) => None,
                (None, None) => return false,
            };
            ssh.check_seq += 1;
            start = Some((role, private, public, ssh.check_seq));
            true
        });
        let Some((role, private, public, seq)) = start else {
            return;
        };
        let pending = bridge.inspect_ssh_key_files(private, public, self.call_options());
        let me = self.me.clone();
        self.spawn(async move {
            let result = pending.await;
            let Some(store) = me.upgrade() else { return };
            let Ok(files) = result else { return };
            store.update(|s| {
                let open = editing(s);
                let ssh = &mut s.profile.ssh;
                if !open || ssh.check_seq != seq {
                    return false;
                }
                if let Some(role) = role {
                    resolve_tilde(ssh, role, &files);
                    *ssh.note_mut(role) = files.check(role).and_then(|c| file_note(role, c));
                    fill_other(ssh, role, &files);
                } else {
                    resolve_tilde(ssh, SshKeyRole::Private, &files);
                    resolve_tilde(ssh, SshKeyRole::Public, &files);
                    write_notes(ssh, &files);
                }
                true
            });
        });
    }

    /// Picks key `index` of the key list for both halves (`None`: "None", which clears both).
    /// A key with no private file next to it clears the private half.
    pub fn choose_ssh_key(&self, index: Option<usize>) {
        let mut changed = false;
        self.update(|s| {
            let ssh = &mut s.profile.ssh;
            let (private, public) = match index {
                None => (String::new(), String::new()),
                Some(i) => match ssh.keys.as_ref().and_then(|k| k.get(i)) {
                    Some(k) => (
                        k.private_key.clone().unwrap_or_default(),
                        k.public_key.clone(),
                    ),
                    None => return false,
                },
            };
            ssh.draft.private_key = private;
            ssh.draft.public_key = public;
            ssh.draft.auto_filled = None;
            ssh.draft.touched = true;
            ssh.private_note = None;
            ssh.public_note = None;
            ssh.check_seq += 1;
            clear_ssh_error(s);
            changed = true;
            true
        });
        if changed {
            self.check_ssh_files();
        }
    }

    /// Opens the system file picker for the half `role` ("Browse…"), starting near the field's
    /// file. The picked file goes into the field and the other half is filled in from the file
    /// next to it when that field is empty or was filled in this way. Cancel changes nothing.
    pub fn browse_ssh_key(&self, role: SshKeyRole) {
        let Some(bridge) = self.deps.bridge.clone() else {
            self.toast(NO_FILE_PICKER, ToastOptions::with_icon("info"));
            return;
        };
        let mut near = None;
        let started = self.update(|s| {
            let ssh = &mut s.profile.ssh;
            if ssh.browsing.is_some() {
                return false;
            }
            ssh.browsing = Some(role);
            near =
                non_blank(ssh.draft.path(role)).or_else(|| non_blank(ssh.draft.path(role.other())));
            true
        });
        if !started {
            return;
        }
        let pending = bridge.pick_file(FilePickRequest {
            title: pick_file_title(role).to_owned(),
            accept: PICK_FILE_ACCEPT.to_owned(),
            near,
            filters: pick_filters(role),
        });
        let opts = self.call_options();
        let me = self.me.clone();
        self.spawn(async move {
            let result = pending.await;
            let Some(store) = me.upgrade() else { return };
            let picked = match result {
                Ok(Some(path)) => path,
                Ok(None) => {
                    store.set(|s| s.profile.ssh.browsing = None);
                    return;
                }
                Err(e) => {
                    tracing::debug!(code = %e.code, "ui.store.filePickerFailed");
                    store.set(|s| {
                        s.profile.ssh.browsing = None;
                        *s.profile.ssh.note_mut(role) = Some(SshFieldNote::problem(NO_PICKER_NOTE));
                    });
                    return;
                }
            };
            let mut seq = 0;
            let mut kept = None;
            store.update(|s| {
                let ssh = &mut s.profile.ssh;
                ssh.browsing = None;
                picked.clone_into(ssh.draft.path_mut(role));
                ssh.draft.touched = true;
                if ssh.draft.auto_filled == Some(role) {
                    ssh.draft.auto_filled = None;
                }
                *ssh.note_mut(role) = None;
                ssh.check_seq += 1;
                seq = ssh.check_seq;
                // The other half the user typed or chose stays, and is checked with the pick.
                kept = non_blank(ssh.draft.path(role.other()))
                    .filter(|_| ssh.draft.auto_filled != Some(role.other()));
                clear_ssh_error(s);
                true
            });
            let checks_other = kept.is_some();
            let (private, public) = match role {
                SshKeyRole::Private => (Some(picked), kept),
                SshKeyRole::Public => (kept, Some(picked)),
            };
            let Ok(files) = bridge.inspect_ssh_key_files(private, public, opts).await else {
                return;
            };
            store.update(|s| {
                let open = editing(s);
                let ssh = &mut s.profile.ssh;
                if !open || ssh.check_seq != seq {
                    return false;
                }
                if checks_other {
                    // Both halves: their notes, and a pair of two keys right away.
                    write_notes(ssh, &files);
                } else {
                    *ssh.note_mut(role) = files.check(role).and_then(|c| file_note(role, c));
                    fill_other(ssh, role, &files);
                }
                true
            });
        });
    }

    /// Typing in the SSH key field of `role`: the value becomes the user's (no longer filled in
    /// by Gitaverse) and its note and save error go away.
    pub fn edit_ssh_key_path(&self, role: SshKeyRole, value: String) {
        self.update(|s| {
            let ssh = &mut s.profile.ssh;
            if ssh.draft.path(role) == value {
                return false;
            }
            *ssh.draft.path_mut(role) = value;
            ssh.draft.touched = true;
            if ssh.draft.auto_filled == Some(role) {
                ssh.draft.auto_filled = None;
            }
            *ssh.note_mut(role) = None;
            ssh.check_seq += 1;
            if s.profile.error.as_ref().and_then(|e| e.field) == Some(role.field()) {
                s.profile.error = None;
            }
            true
        });
    }

    /// "Signing key".
    pub fn set_signing(&self, choice: SigningChoice) {
        self.update(|s| {
            let ssh = &mut s.profile.ssh;
            if ssh.draft.signing == choice {
                return false;
            }
            ssh.draft.signing = choice;
            ssh.draft.touched = true;
            if matches!(
                s.profile.error.as_ref().and_then(|e| e.field),
                Some(ProfileField::Signing | ProfileField::SigningKey)
            ) {
                s.profile.error = None;
            }
            true
        });
    }

    /// Checks both SSH key fields and writes the notes under them (nothing blocks until Save).
    /// The answer of an older check, or one that arrives after an edit, is dropped.
    pub fn check_ssh_files(&self) {
        let Some(bridge) = self.deps.bridge.clone() else {
            return;
        };
        let mut start = None;
        self.update(|s| {
            let ssh = &mut s.profile.ssh;
            let private = non_blank(&ssh.draft.private_key);
            let public = non_blank(&ssh.draft.public_key);
            if private.is_none() && public.is_none() {
                return false;
            }
            ssh.check_seq += 1;
            start = Some((private, public, ssh.check_seq));
            true
        });
        let Some((private, public, seq)) = start else {
            return;
        };
        let pending = bridge.inspect_ssh_key_files(private, public, self.call_options());
        let me = self.me.clone();
        self.spawn(async move {
            let result = pending.await;
            let Some(store) = me.upgrade() else { return };
            store.update(|s| {
                let ssh = &mut s.profile.ssh;
                if ssh.check_seq != seq {
                    return false;
                }
                match result {
                    Ok(files) => write_notes(ssh, &files),
                    Err(e) => tracing::debug!(code = %e.code, "ui.store.sshKeyCheckFailed"),
                }
                true
            });
        });
    }
}

/// Drops a save error at an SSH key field or the signing choice (the fields just changed).
fn clear_ssh_error(s: &mut AppState) {
    if matches!(
        s.profile.error.as_ref().and_then(|e| e.field),
        Some(
            ProfileField::SshKey
                | ProfileField::SshPrivateKey
                | ProfileField::SshPublicKey
                | ProfileField::Signing
        )
    ) {
        s.profile.error = None;
    }
}
