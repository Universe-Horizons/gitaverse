//! The active profile and its git identity, as the title bar and the profile editor show them
//! (Rust addition, F-141). The bridge reads the profile from the core's `profiles.*` methods and
//! the global git config; saving goes back through `profiles.update`, which writes the global
//! git config when [`ProfileView::gitconfig_sync`] is on. No per-commit identity is ever passed:
//! git's own precedence (worktree, repository, global, system config) decides every commit.
//!
//! Identity values are user data: nothing here logs them.

/// A git identity: `user.name`, `user.email` and `user.signingkey`, each `None` when unset.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GitIdentity {
    /// `user.name`.
    pub name: Option<String>,
    /// `user.email`.
    pub email: Option<String>,
    /// `user.signingkey`.
    pub signing_key: Option<String>,
}

impl GitIdentity {
    /// Both a name and an email are set.
    pub fn complete(&self) -> bool {
        self.name.is_some() && self.email.is_some()
    }
}

/// Which key the profile signs commits with: the editor's "Signing key". Whether git signs
/// every commit is `commit.gpgsign`, which the profile does not change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum SigningChoice {
    /// "None": `user.signingkey` is removed.
    #[default]
    None,
    /// "This SSH key": the profile's SSH key, with `gpg.format = ssh`.
    SshKey,
    /// "A GPG key": the GPG key id in [`ProfileEdit::signing_key`].
    GpgKey,
}

impl SigningChoice {
    /// Every choice, in the order the select lists them.
    pub const ALL: [Self; 3] = [Self::None, Self::SshKey, Self::GpgKey];

    /// The option's text.
    pub const fn label(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::SshKey => "This SSH key",
            Self::GpgKey => "A GPG key",
        }
    }
}

/// The active profile as the window shows it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ProfileView {
    /// The profile id (`default` for the first one).
    pub id: String,
    /// The display name.
    pub display_name: String,
    /// Avatar initials of the display name (computed by the bridge).
    pub initials: String,
    /// Avatar colour, a CSS hex colour: the colour the graph gives the profile's own commits.
    pub color: String,
    /// The profile's git identity.
    pub identity: GitIdentity,
    /// Gitaverse writes [`identity`](Self::identity) to the global git config.
    pub gitconfig_sync: bool,
    /// The global git config's identity now (scope global, the last entry wins).
    pub global: GitIdentity,
    /// The SSH private key's path, when the profile names one.
    pub ssh_private_key: Option<String>,
    /// The SSH public key's path (or a public key line), when the profile names one.
    pub ssh_public_key: Option<String>,
    /// How the profile signs commits. [`GitIdentity::signing_key`] of
    /// [`identity`](Self::identity) is the GPG key id.
    pub signing: SigningChoice,
}

impl ProfileView {
    /// The profile's identity has a name and an email.
    pub fn identity_complete(&self) -> bool {
        self.identity.complete()
    }
}

/// The identity a repository's own config (local or worktree scope) sets; it beats the global
/// config, so it wins over the profile's identity in that repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoIdentityOverride {
    /// `user.name` of the repository, when set there.
    pub name: Option<String>,
    /// `user.email` of the repository, when set there.
    pub email: Option<String>,
}

/// The profile editor's draft: the fields as typed (untrimmed).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ProfileEdit {
    /// "Display name".
    pub display_name: String,
    /// "Name (user.name)".
    pub git_name: String,
    /// "Email (user.email)".
    pub git_email: String,
    /// "GPG key id (user.signingkey)"; used with [`SigningChoice::GpgKey`].
    pub signing_key: String,
    /// "Private key": the SSH private key's path.
    pub ssh_private_key: String,
    /// "Public key (.pub)": the SSH public key's path, or a public key line.
    pub ssh_public_key: String,
    /// "Sign commits with".
    pub signing: SigningChoice,
    /// "Use this identity for git (writes your global git config)".
    pub gitconfig_sync: bool,
}

impl ProfileEdit {
    /// The draft of `v`: its stored values, empty where unset.
    pub fn from_view(v: &ProfileView) -> Self {
        Self {
            display_name: v.display_name.clone(),
            git_name: v.identity.name.clone().unwrap_or_default(),
            git_email: v.identity.email.clone().unwrap_or_default(),
            signing_key: v.identity.signing_key.clone().unwrap_or_default(),
            ssh_private_key: v.ssh_private_key.clone().unwrap_or_default(),
            ssh_public_key: v.ssh_public_key.clone().unwrap_or_default(),
            signing: v.signing,
            gitconfig_sync: v.gitconfig_sync,
        }
    }
}

/// A field of the profile editor, where an error is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ProfileField {
    /// "Display name".
    DisplayName,
    /// "Name (user.name)".
    GitName,
    /// "Email (user.email)".
    GitEmail,
    /// "GPG key id (user.signingkey)".
    SigningKey,
    /// "Key in ~/.ssh": the list of keys found in `~/.ssh`.
    SshKey,
    /// "Private key": the SSH private key's path.
    SshPrivateKey,
    /// "Public key (.pub)": the SSH public key's path.
    SshPublicKey,
    /// "Sign commits with".
    Signing,
    /// The "Use this identity for git" check box.
    Sync,
}

/// Why a profile was not saved: a user-facing sentence and the field it belongs to (`None`:
/// shown under the check box, like [`ProfileField::Sync`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileSaveError {
    /// The field, when the error belongs to one.
    pub field: Option<ProfileField>,
    /// The user-facing sentence.
    pub message: String,
}

impl ProfileSaveError {
    /// An error of `field`.
    pub fn at(field: ProfileField, message: impl Into<String>) -> Self {
        Self {
            field: Some(field),
            message: message.into(),
        }
    }
}

/// The longest display name, in characters (the core's limit, 1 to 100).
pub const MAX_DISPLAY_NAME: usize = 100;

/// The message under a blank name or email when the sync is on.
pub const NEEDED_FOR_SYNC: &str = "Needed to write your git config";

/// Client-side pre-check of a draft (trimmed): the display name has 1 to
/// [`MAX_DISPLAY_NAME`] characters; a non-empty email has an `@` and no white space; the sync
/// needs a name and an email ([`NEEDED_FOR_SYNC`] on the blank one); the SSH key fields hold a
/// private key path (not a `.pub`) and a `.pub` path or public key line, both full paths; the
/// signing choice has its key. The files themselves are checked by the store, through the
/// bridge. The core checks again.
pub fn check_profile_edit(e: &ProfileEdit) -> Option<ProfileSaveError> {
    let name = e.display_name.trim();
    if name.is_empty() {
        return Some(ProfileSaveError::at(
            ProfileField::DisplayName,
            "Enter a display name.",
        ));
    }
    if name.chars().count() > MAX_DISPLAY_NAME {
        return Some(ProfileSaveError::at(
            ProfileField::DisplayName,
            format!("A display name has at most {MAX_DISPLAY_NAME} characters."),
        ));
    }
    let email = e.git_email.trim();
    if !email.is_empty() && (!email.contains('@') || email.contains(char::is_whitespace)) {
        return Some(ProfileSaveError::at(
            ProfileField::GitEmail,
            "Enter an email address like name@example.com.",
        ));
    }
    if e.gitconfig_sync {
        if e.git_name.trim().is_empty() {
            return Some(ProfileSaveError::at(ProfileField::GitName, NEEDED_FOR_SYNC));
        }
        if email.is_empty() {
            return Some(ProfileSaveError::at(
                ProfileField::GitEmail,
                NEEDED_FOR_SYNC,
            ));
        }
    }
    check_ssh_edit(e)
}

/// The SSH key and signing part of [`check_profile_edit`].
fn check_ssh_edit(e: &ProfileEdit) -> Option<ProfileSaveError> {
    let private = e.ssh_private_key.trim();
    let public = e.ssh_public_key.trim();
    if !private.is_empty() {
        if is_pub_path(private) {
            return Some(ProfileSaveError::at(
                ProfileField::SshPrivateKey,
                PRIVATE_IS_PUBLIC,
            ));
        }
        if !is_full_path(private) {
            return Some(ProfileSaveError::at(
                ProfileField::SshPrivateKey,
                NOT_FULL_PATH,
            ));
        }
    }
    if !public.is_empty() && !looks_like_public_key_line(public) {
        if !is_pub_path(public) {
            return Some(ProfileSaveError::at(
                ProfileField::SshPublicKey,
                PUBLIC_NOT_PUB,
            ));
        }
        if !is_full_path(public) {
            return Some(ProfileSaveError::at(
                ProfileField::SshPublicKey,
                NOT_FULL_PATH,
            ));
        }
    }
    match e.signing {
        SigningChoice::SshKey if private.is_empty() && public.is_empty() => Some(
            ProfileSaveError::at(ProfileField::Signing, SSH_SIGNING_NEEDS_KEY),
        ),
        SigningChoice::GpgKey if e.signing_key.trim().is_empty() => Some(ProfileSaveError::at(
            ProfileField::SigningKey,
            GPG_SIGNING_NEEDS_KEY,
        )),
        _ => None,
    }
}

/// Under the private key field: a `.pub` file was given.
pub const PRIVATE_IS_PUBLIC: &str =
    "This is a public key (.pub). Choose the private key: the same name without .pub.";
/// Under the public key field: neither a `.pub` file nor a public key line.
pub const PUBLIC_NOT_PUB: &str =
    "Choose the .pub file, or paste a public key line (ssh-ed25519 AAAA…).";
/// Under an SSH key field: a relative path.
pub const NOT_FULL_PATH: &str = "Enter the full path, starting with / or ~/.";
/// Under "Signing key": signing with SSH but no key chosen.
pub const SSH_SIGNING_NEEDS_KEY: &str = "Choose an SSH key above, or set Signing key to None.";
/// Under the GPG key id: signing with GPG but no key id.
pub const GPG_SIGNING_NEEDS_KEY: &str = "Enter your GPG key id, or set Signing key to None.";
/// Under the public key field: the two halves are different keys.
pub const NOT_THE_SAME_KEY: &str = "This public key does not belong to the private key above.";

/// A path ending in `.pub` (any case).
fn is_pub_path(value: &str) -> bool {
    value.to_ascii_lowercase().ends_with(".pub")
}

/// A full path: `/`, `~/` (`~\`), `~` alone, a drive letter (`C:\`, `C:/`) or a UNC path.
fn is_full_path(value: &str) -> bool {
    let b = value.as_bytes();
    value.starts_with('/')
        || value == "~"
        || value.starts_with("~/")
        || value.starts_with("~\\")
        || value.starts_with("\\\\")
        || (b.len() >= 3
            && b[0].is_ascii_alphabetic()
            && b[1] == b':'
            && matches!(b[2], b'\\' | b'/'))
}

/// Whether `value` is a public key line (`ssh-ed25519 AAAA… [comment]`), optionally prefixed by
/// `key::`, rather than a path: an SSH key type (`ssh-*`, `sk-*`,
/// `ecdsa-sha2-nistp{256,384,521}`) followed by a second word.
pub fn looks_like_public_key_line(value: &str) -> bool {
    let line = value.trim();
    let line = line.strip_prefix("key::").unwrap_or(line);
    let mut words = line.split_whitespace();
    words.next().is_some_and(|t| {
        (t.starts_with("ssh-") && t.len() > 4)
            || (t.starts_with("sk-") && t.len() > 3)
            || matches!(
                t,
                "ecdsa-sha2-nistp256" | "ecdsa-sha2-nistp384" | "ecdsa-sha2-nistp521"
            )
    }) && words.next().is_some()
}

/// The value the sync writes to `user.signingkey` for an SSH key pair (trimmed fields, blanks
/// unset), the rule of the core's `ProfileIdentity::git_signing_key`: the public key path when
/// the private key is unset or sits next to it (`<private>.pub`); else the private key path;
/// else `key::<public key line>`. `None` when both are blank.
pub fn ssh_signing_value(private: &str, public: &str) -> Option<String> {
    let private = Some(private.trim()).filter(|v| !v.is_empty());
    let public = Some(public.trim()).filter(|v| !v.is_empty());
    let line = public.filter(|p| looks_like_public_key_line(p));
    let path = public.filter(|p| !looks_like_public_key_line(p));
    if let Some(p) = path
        && private.is_none_or(|k| p == format!("{k}.pub"))
    {
        return Some(p.to_owned());
    }
    if let Some(k) = private {
        return Some(k.to_owned());
    }
    if let Some(l) = line {
        return Some(if l.starts_with("key::") {
            l.to_owned()
        } else {
            format!("key::{l}")
        });
    }
    path.map(str::to_owned)
}

/// The line under "Signing key": exactly what saving writes to git.
pub fn signing_preview(draft: &SshKeyDraft, gpg_id: &str, sync: bool) -> String {
    if !sync {
        return "Saved with the profile; your git config is not changed.".to_owned();
    }
    match draft.signing {
        SigningChoice::None => "Removes user.signingkey.".to_owned(),
        SigningChoice::GpgKey => match gpg_id.trim() {
            "" => "Writes your GPG key id to user.signingkey.".to_owned(),
            id => format!("Writes user.signingkey = {id}."),
        },
        SigningChoice::SshKey => match ssh_signing_value(&draft.private_key, &draft.public_key) {
            Some(v) => format!("Writes user.signingkey = {v} and gpg.format = ssh."),
            None => "Writes the SSH key above to user.signingkey, and gpg.format = ssh.".to_owned(),
        },
    }
}

/// Under "Signing key", while a key is chosen: git signs a commit only when `commit.gpgsign`
/// is on, and saving does not change it.
pub const GPGSIGN_TEXT: &str = "Git signs commits with this key only when commit.gpgsign is true. \
Saving does not change it (git config --global commit.gpgsign true turns it on).";

/// Under "Signing key" while it is None and an SSH key is filled in: the key is saved but used
/// for nothing.
pub const SSH_KEY_UNUSED_TEXT: &str =
    "The SSH key above is saved but not used. Choose This SSH key to sign with it.";

/// The note under "Signing key": [`GPGSIGN_TEXT`] while signing with a key,
/// [`SSH_KEY_UNUSED_TEXT`] while signing is None and an SSH key is filled in, else nothing.
pub fn signing_note(draft: &SshKeyDraft) -> Option<&'static str> {
    match draft.signing {
        SigningChoice::SshKey | SigningChoice::GpgKey => Some(GPGSIGN_TEXT),
        SigningChoice::None
            if !draft.private_key.trim().is_empty() || !draft.public_key.trim().is_empty() =>
        {
            Some(SSH_KEY_UNUSED_TEXT)
        }
        SigningChoice::None => None,
    }
}

/// The file picker's accept button (Browse…).
pub const PICK_FILE_ACCEPT: &str = "Choose";

/// The file picker's title for the half `role`.
pub const fn pick_file_title(role: SshKeyRole) -> &'static str {
    match role {
        SshKeyRole::Private => "Choose your SSH private key",
        SshKeyRole::Public => "Choose your SSH public key (.pub)",
    }
}

/// Which half of an SSH key pair.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SshKeyRole {
    /// The private key (stays on this computer).
    Private,
    /// The public key (`.pub`).
    Public,
}

impl SshKeyRole {
    /// The other half.
    #[must_use]
    pub const fn other(self) -> Self {
        match self {
            Self::Private => Self::Public,
            Self::Public => Self::Private,
        }
    }

    /// The editor field of this half.
    pub const fn field(self) -> ProfileField {
        match self {
            Self::Private => ProfileField::SshPrivateKey,
            Self::Public => ProfileField::SshPublicKey,
        }
    }
}

/// A key found in `~/.ssh` (`signing.listSshKeys`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SshKeyChoice {
    /// The file name without `.pub` (`id_ed25519`).
    pub name: String,
    /// The key type (`ssh-ed25519`).
    pub key_type: String,
    /// The key's comment (may be empty).
    pub comment: String,
    /// The `.pub` file's path.
    pub public_key: String,
    /// The private key next to it, when that file exists.
    pub private_key: Option<String>,
}

/// What a file given as one half of an SSH key pair is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SshKeyFileKind {
    /// Nothing at that path.
    Missing,
    /// A relative path.
    NotAbsolute,
    /// A folder or another non-file.
    NotAFile,
    /// An SSH private key.
    PrivateKey,
    /// A `.pub` file.
    PublicKey,
    /// A public key line given instead of a path.
    PublicKeyLine,
    /// A file that is not an SSH key.
    NotAKey,
    /// The file could not be read.
    Unreadable,
}

/// One checked half (never file content).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SshKeyFileCheck {
    /// The resolved path (`~/` expanded), or the key line as given.
    pub path: String,
    /// What it is.
    pub kind: SshKeyFileKind,
    /// The key type of a public key.
    pub key_type: Option<String>,
    /// The comment of a public key.
    pub comment: Option<String>,
}

/// Both halves, checked (`signing.inspectSshKeyFiles`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SshKeyFiles {
    /// The private key, when one was given.
    pub private_key: Option<SshKeyFileCheck>,
    /// The public key, when one was given.
    pub public_key: Option<SshKeyFileCheck>,
    /// The file next to the public key without `.pub`, when it exists.
    pub sibling_private: Option<String>,
    /// The file next to the private key with `.pub`, when it exists.
    pub sibling_public: Option<String>,
    /// Whether the halves are the same key, when that can be told.
    pub same_key: Option<bool>,
}

impl SshKeyFiles {
    /// The check of `role`.
    pub fn check(&self, role: SshKeyRole) -> Option<&SshKeyFileCheck> {
        match role {
            SshKeyRole::Private => self.private_key.as_ref(),
            SshKeyRole::Public => self.public_key.as_ref(),
        }
    }

    /// The file next to the half `role`, which belongs in the other field.
    pub fn sibling_of(&self, role: SshKeyRole) -> Option<&str> {
        match role {
            SshKeyRole::Private => self.sibling_public.as_deref(),
            SshKeyRole::Public => self.sibling_private.as_deref(),
        }
    }
}

/// The SSH half of the editor's draft. It lives in the store, not in the dialog's fields,
/// because Browse… and the key list fill it while the dialog waits.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SshKeyDraft {
    /// "Private key" as typed or picked.
    pub private_key: String,
    /// "Public key (.pub)" as typed or picked.
    pub public_key: String,
    /// "Sign commits with".
    pub signing: SigningChoice,
    /// The field Gitaverse filled from the file next to the other one; typing in it makes it
    /// the user's.
    pub auto_filled: Option<SshKeyRole>,
    /// The user changed the SSH fields since the dialog opened (a reload of the profile then
    /// leaves them alone).
    pub touched: bool,
}

impl SshKeyDraft {
    /// The draft of `v`'s stored SSH key and signing choice.
    pub fn from_view(v: &ProfileView) -> Self {
        Self {
            private_key: v.ssh_private_key.clone().unwrap_or_default(),
            public_key: v.ssh_public_key.clone().unwrap_or_default(),
            signing: v.signing,
            auto_filled: None,
            touched: false,
        }
    }

    /// The field of `role`.
    pub fn path(&self, role: SshKeyRole) -> &str {
        match role {
            SshKeyRole::Private => &self.private_key,
            SshKeyRole::Public => &self.public_key,
        }
    }

    /// The field of `role`, to change.
    pub fn path_mut(&mut self, role: SshKeyRole) -> &mut String {
        match role {
            SshKeyRole::Private => &mut self.private_key,
            SshKeyRole::Public => &mut self.public_key,
        }
    }
}

/// A note under an SSH key field after a check: a status (muted, announced politely) or a
/// problem (shown like an error, but only blocking on Save).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SshFieldNote {
    /// The sentence.
    pub message: String,
    /// A problem rather than a status.
    pub problem: bool,
}

impl SshFieldNote {
    /// A status note.
    pub fn status(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            problem: false,
        }
    }

    /// A problem note.
    pub fn problem(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            problem: true,
        }
    }
}

/// The SSH key part of the profile editor.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ProfileSshState {
    /// The SSH fields and the signing choice.
    pub draft: SshKeyDraft,
    /// The keys found in `~/.ssh`; `None` while loading (or without a backend).
    pub keys: Option<Vec<SshKeyChoice>>,
    /// Why the keys could not be listed.
    pub keys_error: Option<String>,
    /// A file picker is open for this half.
    pub browsing: Option<SshKeyRole>,
    /// The note under "Private key".
    pub private_note: Option<SshFieldNote>,
    /// The note under "Public key (.pub)".
    pub public_note: Option<SshFieldNote>,
    /// Bumped by every check and edit; an answer of an older check is dropped.
    pub check_seq: u64,
}

impl ProfileSshState {
    /// The note under the field of `role`.
    pub fn note(&self, role: SshKeyRole) -> Option<&SshFieldNote> {
        match role {
            SshKeyRole::Private => self.private_note.as_ref(),
            SshKeyRole::Public => self.public_note.as_ref(),
        }
    }

    /// The note under the field of `role`, to change.
    pub fn note_mut(&mut self, role: SshKeyRole) -> &mut Option<SshFieldNote> {
        match role {
            SshKeyRole::Private => &mut self.private_note,
            SshKeyRole::Public => &mut self.public_note,
        }
    }
}

/// The key list's "None" option.
pub const SSH_KEY_NONE: &str = "None";
/// The key list's option while the fields name files that are not in it.
pub const SSH_KEY_OTHER: &str = "Other files";

/// A key's option in the list: `<name> · <type without "ssh-"> · <comment>`, and
/// ` · public key only` when there is no private key next to it.
pub fn ssh_key_option_label(k: &SshKeyChoice) -> String {
    let kind = k.key_type.strip_prefix("ssh-").unwrap_or(&k.key_type);
    let mut label = format!("{} · {kind}", k.name);
    if !k.comment.is_empty() {
        label.push_str(" · ");
        label.push_str(&k.comment);
    }
    if k.private_key.is_none() {
        label.push_str(" · public key only");
    }
    label
}

/// The index in [`ProfileSshState::keys`] of the key the fields name (its `.pub` is the public
/// field, or, with an empty public field, its private key is the private field).
pub fn selected_ssh_key(st: &ProfileSshState) -> Option<usize> {
    let keys = st.keys.as_ref()?;
    let public = st.draft.public_key.trim();
    let private = st.draft.private_key.trim();
    keys.iter().position(|k| {
        if public.is_empty() {
            !private.is_empty() && k.private_key.as_deref() == Some(private)
        } else {
            k.public_key == public
        }
    })
}

/// The options of "Key in ~/.ssh" and the selected one: "None", one per key found, and
/// "Other files" while the fields name files that are not in the list.
pub fn ssh_key_options(st: &ProfileSshState) -> (Vec<String>, usize) {
    let mut options = vec![SSH_KEY_NONE.to_owned()];
    options.extend(st.keys.iter().flatten().map(ssh_key_option_label));
    let empty = st.draft.private_key.trim().is_empty() && st.draft.public_key.trim().is_empty();
    let selected = match selected_ssh_key(st) {
        Some(i) => i + 1,
        None if empty => 0,
        None => {
            options.push(SSH_KEY_OTHER.to_owned());
            options.len() - 1
        }
    };
    (options, selected)
}

/// The status line under the key list: loading, none found, or why it failed; `None` once
/// keys are listed.
pub fn ssh_keys_status(st: &ProfileSshState) -> Option<String> {
    if let Some(e) = &st.keys_error {
        return Some(format!("Could not read ~/.ssh: {e}"));
    }
    match &st.keys {
        None => Some("Looking for keys in ~/.ssh…".to_owned()),
        Some(keys) if keys.is_empty() => Some(
            "No keys in ~/.ssh. Choose the files with Browse…, or create one with ssh-keygen -t ed25519."
                .to_owned(),
        ),
        Some(_) => None,
    }
}

/// What is wrong with a checked half, as the sentence under its field; `None` when it is the
/// right kind of key.
pub fn file_problem(role: SshKeyRole, c: &SshKeyFileCheck) -> Option<String> {
    use SshKeyFileKind as K;
    let text = match (role, c.kind) {
        (_, K::Missing) => "No file at this path.",
        (_, K::NotAbsolute) => NOT_FULL_PATH,
        (_, K::NotAFile) => "This is a folder. Choose the key file.",
        (_, K::Unreadable) => "Gitaverse could not read this file.",
        (SshKeyRole::Private, K::PrivateKey)
        | (SshKeyRole::Public, K::PublicKey | K::PublicKeyLine) => return None,
        (SshKeyRole::Private, K::PublicKey | K::PublicKeyLine) => PRIVATE_IS_PUBLIC,
        (SshKeyRole::Private, K::NotAKey) => "This file is not an SSH private key.",
        (SshKeyRole::Public, K::PrivateKey) => {
            "This is a private key. Choose the .pub file next to it."
        }
        (SshKeyRole::Public, K::NotAKey) => "This file is not an SSH public key.",
    };
    Some(text.to_owned())
}
/// The last part of a path (after `/` or `\`): the file name a long path may hide.
/// The last part of a path (after `/` or `\\`): the file name a long path may hide.
fn file_name(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

/// The muted status under a half that is the right kind of key, naming the file (a long path
/// may hide it in the field): the public key's file, type and comment (`id_ed25519.pub ·
/// ssh-ed25519 · alex@example.com`; a key line has no file), "Private key found: `id_ed25519`."
/// for a private key.
pub fn file_status(role: SshKeyRole, c: &SshKeyFileCheck) -> Option<String> {
    if file_problem(role, c).is_some() {
        return None;
    }
    match role {
        SshKeyRole::Private => Some(format!("Private key found: {}.", file_name(&c.path))),
        SshKeyRole::Public => {
            let mut parts = Vec::new();
            if c.kind == SshKeyFileKind::PublicKey {
                parts.push(file_name(&c.path).to_owned());
            }
            parts.push(
                c.key_type
                    .clone()
                    .unwrap_or_else(|| "Public key".to_owned()),
            );
            parts.extend(c.comment.clone());
            Some(parts.join(" · "))
        }
    }
}

/// The note of a checked half: its problem, else its status.
pub fn file_note(role: SshKeyRole, c: &SshKeyFileCheck) -> Option<SshFieldNote> {
    file_problem(role, c)
        .map(SshFieldNote::problem)
        .or_else(|| file_status(role, c).map(SshFieldNote::status))
}

/// The problem of the pair as a whole: two halves of different keys (known only for an
/// OpenSSH-format private key).
pub fn pair_problem(f: &SshKeyFiles) -> Option<(ProfileField, String)> {
    (f.same_key == Some(false)).then(|| (ProfileField::SshPublicKey, NOT_THE_SAME_KEY.to_owned()))
}

/// The status after Gitaverse filled the half `role` from the file next to the other.
pub fn filled_note(role: SshKeyRole) -> SshFieldNote {
    SshFieldNote::status(match role {
        SshKeyRole::Private => "Filled the private key from the file next to it.",
        SshKeyRole::Public => "Filled the public key from the file next to it.",
    })
}

/// Avatar initials of a display name, the rule the bridge uses for [`ProfileView::initials`]
/// (and the graph for authors): the first letters of the first and last words, or the first two
/// letters of a single word, upper-cased; `"?"` for a blank name. Words are split at white
/// space, `.`, `_` and `-`. The profile editor uses it for its live preview.
pub fn initials_of(name: &str) -> String {
    let parts: Vec<&str> = name
        .trim()
        .split(|c: char| c.is_whitespace() || matches!(c, '.' | '_' | '-'))
        .filter(|p| !p.is_empty())
        .collect();
    match parts.as_slice() {
        [first, .., last] => first
            .chars()
            .take(1)
            .chain(last.chars().take(1))
            .collect::<String>()
            .to_uppercase(),
        [only] => only.chars().take(2).collect::<String>().to_uppercase(),
        [] => "?".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edit(name: &str, git_name: &str, email: &str, sync: bool) -> ProfileEdit {
        ProfileEdit {
            display_name: name.to_owned(),
            git_name: git_name.to_owned(),
            git_email: email.to_owned(),
            gitconfig_sync: sync,
            ..ProfileEdit::default()
        }
    }

    fn field(e: &ProfileEdit) -> Option<ProfileField> {
        check_profile_edit(e).and_then(|e| e.field)
    }

    #[test]
    fn a_complete_draft_passes() {
        assert_eq!(
            check_profile_edit(&edit(
                " Alex Example ",
                "Alex Example",
                "alex@example.com",
                true
            )),
            None
        );
        assert_eq!(check_profile_edit(&edit("Alex", "", "", false)), None);
    }

    #[test]
    fn the_display_name_is_required_and_limited() {
        assert_eq!(
            field(&edit("   ", "", "", false)),
            Some(ProfileField::DisplayName)
        );
        assert_eq!(
            field(&edit(&"x".repeat(101), "", "", false)),
            Some(ProfileField::DisplayName)
        );
        assert_eq!(field(&edit(&"é".repeat(100), "", "", false)), None);
    }

    #[test]
    fn a_non_empty_email_needs_an_at_and_no_white_space() {
        assert_eq!(
            field(&edit("A", "", "alex.example.com", false)),
            Some(ProfileField::GitEmail)
        );
        assert_eq!(
            field(&edit("A", "", "alex @example.com", false)),
            Some(ProfileField::GitEmail)
        );
        assert_eq!(field(&edit("A", "", "  alex@example.com ", false)), None);
    }

    #[test]
    fn the_sync_needs_a_name_and_an_email() {
        let e = check_profile_edit(&edit("A", " ", "alex@example.com", true)).unwrap();
        assert_eq!(
            e,
            ProfileSaveError::at(ProfileField::GitName, NEEDED_FOR_SYNC)
        );
        let e = check_profile_edit(&edit("A", "Alex", "", true)).unwrap();
        assert_eq!(
            e,
            ProfileSaveError::at(ProfileField::GitEmail, NEEDED_FOR_SYNC)
        );
        assert_eq!(check_profile_edit(&edit("A", "", "", false)), None);
    }

    #[test]
    fn from_view_prefills_every_field() {
        let v = ProfileView {
            id: "default".to_owned(),
            display_name: "Alex Example".to_owned(),
            initials: "AE".to_owned(),
            color: "#56B4E9".to_owned(),
            identity: GitIdentity {
                name: Some("Alex".to_owned()),
                email: None,
                signing_key: Some("ABC123".to_owned()),
            },
            gitconfig_sync: false,
            global: GitIdentity::default(),
            ssh_private_key: Some("/home/alex/.ssh/id_ed25519".to_owned()),
            ssh_public_key: None,
            signing: SigningChoice::GpgKey,
        };
        assert_eq!(
            ProfileEdit::from_view(&v),
            ProfileEdit {
                display_name: "Alex Example".to_owned(),
                git_name: "Alex".to_owned(),
                git_email: String::new(),
                signing_key: "ABC123".to_owned(),
                ssh_private_key: "/home/alex/.ssh/id_ed25519".to_owned(),
                ssh_public_key: String::new(),
                signing: SigningChoice::GpgKey,
                gitconfig_sync: false,
            }
        );
        let draft = SshKeyDraft::from_view(&v);
        assert_eq!(draft.private_key, "/home/alex/.ssh/id_ed25519");
        assert_eq!(draft.signing, SigningChoice::GpgKey);
        assert!(!draft.touched && draft.auto_filled.is_none());
        assert!(!v.identity_complete());
    }

    #[test]
    fn initials_follow_the_graph_rule() {
        assert_eq!(initials_of("Alex Example"), "AE");
        assert_eq!(initials_of("alex"), "AL");
        assert_eq!(initials_of("alex.q.example"), "AE");
        assert_eq!(initials_of("  "), "?");
    }

    fn ssh_edit(private: &str, public: &str, signing: SigningChoice) -> ProfileEdit {
        ProfileEdit {
            ssh_private_key: private.to_owned(),
            ssh_public_key: public.to_owned(),
            signing,
            ..edit("Alex", "", "", false)
        }
    }

    fn found(e: &ProfileEdit) -> Option<(ProfileField, String)> {
        check_profile_edit(e).map(|e| (e.field.unwrap(), e.message))
    }

    #[test]
    fn the_ssh_fields_and_the_signing_choice_are_checked_with_their_field() {
        use SigningChoice as S;
        let rows: [(ProfileEdit, Option<(ProfileField, &str)>); 9] = [
            (ssh_edit("/k/id", "/k/id.pub", S::SshKey), None),
            (ssh_edit("~/.ssh/id", "", S::SshKey), None),
            (ssh_edit("", "ssh-ed25519 AAAA c", S::SshKey), None),
            (
                ssh_edit("/k/id.pub", "", S::None),
                Some((ProfileField::SshPrivateKey, PRIVATE_IS_PUBLIC)),
            ),
            (
                ssh_edit("id_ed25519", "", S::None),
                Some((ProfileField::SshPrivateKey, NOT_FULL_PATH)),
            ),
            (
                ssh_edit("", "/k/id", S::None),
                Some((ProfileField::SshPublicKey, PUBLIC_NOT_PUB)),
            ),
            (
                ssh_edit("", "id.pub", S::None),
                Some((ProfileField::SshPublicKey, NOT_FULL_PATH)),
            ),
            (
                ssh_edit(" ", "", S::SshKey),
                Some((ProfileField::Signing, SSH_SIGNING_NEEDS_KEY)),
            ),
            (
                ssh_edit("", "", S::GpgKey),
                Some((ProfileField::SigningKey, GPG_SIGNING_NEEDS_KEY)),
            ),
        ];
        for (e, want) in rows {
            assert_eq!(found(&e), want.map(|(f, m)| (f, m.to_owned())), "{e:?}");
        }
        let gpg = ProfileEdit {
            signing_key: "3AA5C34371567BD2".to_owned(),
            ..ssh_edit("", "", S::GpgKey)
        };
        assert_eq!(found(&gpg), None);
        assert_eq!(
            found(&ssh_edit("C:\\Users\\a\\.ssh\\id", "", S::SshKey)),
            None
        );
    }

    #[test]
    fn public_key_lines_are_told_from_paths() {
        assert!(looks_like_public_key_line(
            "ssh-ed25519 AAAA alex@example.com"
        ));
        assert!(looks_like_public_key_line(" key::ssh-rsa AAAA"));
        assert!(looks_like_public_key_line("ecdsa-sha2-nistp384 AAAA"));
        assert!(looks_like_public_key_line(
            "sk-ssh-ed25519@openssh.com AAAA"
        ));
        assert!(!looks_like_public_key_line("ssh-ed25519"));
        assert!(!looks_like_public_key_line("/home/alex/.ssh/id.pub"));
        assert!(!looks_like_public_key_line("3AA5C34371567BD2"));
    }

    /// The same table as the core's `the_git_signing_key_follows_one_rule`
    /// (`gitaverse-app-settings`), which this crate cannot depend on.
    #[test]
    fn the_preview_follows_the_cores_signing_key_rule() {
        let rows: [(&str, &str, Option<&str>); 7] = [
            ("/k/id", "/k/id.pub", Some("/k/id.pub")),
            ("", "/k/id.pub", Some("/k/id.pub")),
            ("/k/id", "/other/id.pub", Some("/k/id")),
            ("/k/id", "", Some("/k/id")),
            ("", "ssh-ed25519 AAAA c", Some("key::ssh-ed25519 AAAA c")),
            ("", "key::ssh-ed25519 AAAA", Some("key::ssh-ed25519 AAAA")),
            ("/k/id", "ssh-ed25519 AAAA", Some("/k/id")),
        ];
        for (private, public, want) in rows {
            assert_eq!(
                ssh_signing_value(private, public).as_deref(),
                want,
                "{private} {public}"
            );
        }
        assert_eq!(ssh_signing_value(" ", ""), None);
        let draft = |signing| SshKeyDraft {
            private_key: "/k/id".to_owned(),
            public_key: "/k/id.pub".to_owned(),
            signing,
            ..SshKeyDraft::default()
        };
        assert_eq!(
            signing_preview(&draft(SigningChoice::SshKey), "", true),
            "Writes user.signingkey = /k/id.pub and gpg.format = ssh."
        );
        assert_eq!(
            signing_preview(&draft(SigningChoice::GpgKey), " 3AA5 ", true),
            "Writes user.signingkey = 3AA5."
        );
        assert_eq!(
            signing_preview(&draft(SigningChoice::None), "", true),
            "Removes user.signingkey."
        );
        assert_eq!(
            signing_preview(&draft(SigningChoice::SshKey), "", false),
            "Saved with the profile; your git config is not changed."
        );
    }

    #[test]
    fn the_signing_note_names_commit_gpgsign_or_an_unused_key() {
        let mut d = SshKeyDraft {
            signing: SigningChoice::SshKey,
            ..SshKeyDraft::default()
        };
        assert_eq!(signing_note(&d), Some(GPGSIGN_TEXT));
        d.signing = SigningChoice::GpgKey;
        assert_eq!(signing_note(&d), Some(GPGSIGN_TEXT));
        d.signing = SigningChoice::None;
        assert_eq!(signing_note(&d), None);
        d.public_key = "/k/id.pub".to_owned();
        assert_eq!(signing_note(&d), Some(SSH_KEY_UNUSED_TEXT));
        assert!(GPGSIGN_TEXT.contains("commit.gpgsign"));
    }

    fn key(name: &str, comment: &str, private: bool) -> SshKeyChoice {
        SshKeyChoice {
            name: name.to_owned(),
            key_type: "ssh-ed25519".to_owned(),
            comment: comment.to_owned(),
            public_key: format!("/h/.ssh/{name}.pub"),
            private_key: private.then(|| format!("/h/.ssh/{name}")),
        }
    }

    #[test]
    fn the_key_list_offers_none_the_keys_and_other_files() {
        assert_eq!(
            ssh_key_option_label(&key("id_ed25519", "alex@example.com", true)),
            "id_ed25519 · ed25519 · alex@example.com"
        );
        assert_eq!(
            ssh_key_option_label(&key("work", "", false)),
            "work · ed25519 · public key only"
        );
        let mut st = ProfileSshState {
            keys: Some(vec![key("a", "x", true), key("b", "", false)]),
            ..ProfileSshState::default()
        };
        let (options, selected) = ssh_key_options(&st);
        assert_eq!(options.len(), 3);
        assert_eq!((options[0].as_str(), selected), (SSH_KEY_NONE, 0));
        st.draft.public_key = "/h/.ssh/b.pub".to_owned();
        assert_eq!(ssh_key_options(&st).1, 2);
        st.draft.public_key = String::new();
        st.draft.private_key = "/h/.ssh/a".to_owned();
        assert_eq!(ssh_key_options(&st).1, 1);
        st.draft.private_key = "/elsewhere/id".to_owned();
        let (options, selected) = ssh_key_options(&st);
        assert_eq!((options.len(), selected), (4, 3));
        assert_eq!(options[3], SSH_KEY_OTHER);
        // While loading, the fields still show as other files.
        st.keys = None;
        assert_eq!(
            ssh_key_options(&st),
            (vec![SSH_KEY_NONE.to_owned(), SSH_KEY_OTHER.to_owned()], 1)
        );
    }

    #[test]
    fn the_key_list_status_says_loading_none_or_why() {
        let mut st = ProfileSshState::default();
        assert_eq!(
            ssh_keys_status(&st).as_deref(),
            Some("Looking for keys in ~/.ssh…")
        );
        st.keys = Some(Vec::new());
        assert!(
            ssh_keys_status(&st)
                .unwrap()
                .starts_with("No keys in ~/.ssh.")
        );
        st.keys = Some(vec![key("a", "", true)]);
        assert_eq!(ssh_keys_status(&st), None);
        st.keys_error = Some("Permission denied".to_owned());
        assert_eq!(
            ssh_keys_status(&st).as_deref(),
            Some("Could not read ~/.ssh: Permission denied")
        );
    }

    #[test]
    fn each_file_problem_has_its_sentence() {
        use SshKeyFileKind as K;
        let c = |kind| SshKeyFileCheck {
            path: "/h/.ssh/id.pub".to_owned(),
            kind,
            key_type: Some("ssh-ed25519".to_owned()),
            comment: Some("alex@example.com".to_owned()),
        };
        let private = |k| file_problem(SshKeyRole::Private, &c(k));
        let public = |k| file_problem(SshKeyRole::Public, &c(k));
        assert_eq!(
            private(K::Missing).as_deref(),
            Some("No file at this path.")
        );
        assert_eq!(private(K::NotAbsolute).as_deref(), Some(NOT_FULL_PATH));
        assert_eq!(
            private(K::NotAFile).as_deref(),
            Some("This is a folder. Choose the key file.")
        );
        assert_eq!(private(K::PublicKey).as_deref(), Some(PRIVATE_IS_PUBLIC));
        assert_eq!(
            private(K::NotAKey).as_deref(),
            Some("This file is not an SSH private key.")
        );
        assert_eq!(private(K::PrivateKey), None);
        assert_eq!(
            public(K::PrivateKey).as_deref(),
            Some("This is a private key. Choose the .pub file next to it.")
        );
        assert_eq!(
            public(K::NotAKey).as_deref(),
            Some("This file is not an SSH public key.")
        );
        assert_eq!(public(K::PublicKey), None);
        assert_eq!(public(K::PublicKeyLine), None);
        assert!(public(K::Unreadable).is_some());
        assert_eq!(
            file_note(SshKeyRole::Public, &c(K::PublicKey)),
            Some(SshFieldNote::status(
                "id.pub · ssh-ed25519 · alex@example.com"
            ))
        );
        assert_eq!(
            file_note(SshKeyRole::Public, &c(K::PublicKeyLine)),
            Some(SshFieldNote::status("ssh-ed25519 · alex@example.com"))
        );
        let private = SshKeyFileCheck {
            path: "C:\\Users\\a\\.ssh\\id_ed25519".to_owned(),
            ..c(K::PrivateKey)
        };
        assert_eq!(
            file_status(SshKeyRole::Private, &private).as_deref(),
            Some("Private key found: id_ed25519.")
        );
        assert_eq!(
            file_note(SshKeyRole::Public, &c(K::Missing)),
            Some(SshFieldNote::problem("No file at this path."))
        );
        let files = SshKeyFiles {
            same_key: Some(false),
            ..SshKeyFiles::default()
        };
        assert_eq!(
            pair_problem(&files),
            Some((ProfileField::SshPublicKey, NOT_THE_SAME_KEY.to_owned()))
        );
        assert_eq!(pair_problem(&SshKeyFiles::default()), None);
    }
}
