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

/// The active profile as the window shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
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
    /// "Signing key (user.signingkey)"; empty for none.
    pub signing_key: String,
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
    /// "Signing key (user.signingkey)".
    SigningKey,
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
/// needs a name and an email ([`NEEDED_FOR_SYNC`] on the blank one). The core checks again.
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
    None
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
            signing_key: String::new(),
            gitconfig_sync: sync,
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
        };
        assert_eq!(
            ProfileEdit::from_view(&v),
            ProfileEdit {
                display_name: "Alex Example".to_owned(),
                git_name: "Alex".to_owned(),
                git_email: String::new(),
                signing_key: "ABC123".to_owned(),
                gitconfig_sync: false,
            }
        );
        assert!(!v.identity_complete());
    }

    #[test]
    fn initials_follow_the_graph_rule() {
        assert_eq!(initials_of("Alex Example"), "AE");
        assert_eq!(initials_of("alex"), "AL");
        assert_eq!(initials_of("alex.q.example"), "AE");
        assert_eq!(initials_of("  "), "?");
    }
}
