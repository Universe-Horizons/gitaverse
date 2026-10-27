//! Commit message templates: named templates stored in the settings (`commit.templates`, also
//! per repository) with `{branch}`, `{ticket}` and `{date}` placeholders. Port of
//! `settings/commit-templates.ts`.

use std::collections::HashSet;
use std::sync::Arc;

use gitaverse_kernel::{AppError, Message, Result};

use crate::errors::{invalid, js_prefix, js_trim, slug};
use crate::model::{CommitTemplate, SettingOrigin, setting};
use crate::settings_service::{SettingsReadOptions, SettingsService, SettingsWriteOptions};

/// Values available to a template (TS `CommitTemplateContext`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CommitTemplateContext {
    /// Short branch name, e.g. `feature/PROJ-123-login`.
    pub branch: Option<String>,
    /// Overrides the ticket derived from the branch.
    pub ticket: Option<String>,
    /// Already formatted date text.
    pub date: Option<String>,
}

/// The first issue key (`ABC-123`) of a branch name: an upper-case letter, 1 to 9 more
/// upper-case letters or digits, a dash and 1 to 9 digits, not glued to other letters or
/// digits on either side.
pub fn ticket_from_branch(branch: &str) -> Option<String> {
    // The TS regex `(?:^|[^A-Za-z0-9])([A-Z][A-Z0-9]{1,9}-\d{1,9})(?![A-Za-z0-9])`, scanned by
    // hand. No backtracking is needed: `-` ends the key run and the digit run is maximal.
    let chars: Vec<char> = branch.chars().collect();
    let alnum = |c: Option<&char>| c.is_some_and(char::is_ascii_alphanumeric);
    for start in 0..chars.len() {
        if start > 0 && alnum(chars.get(start - 1)) {
            continue;
        }
        if !chars.get(start).is_some_and(char::is_ascii_uppercase) {
            continue;
        }
        let key_run = chars
            .iter()
            .skip(start + 1)
            .take_while(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
            .count();
        let dash = start + 1 + key_run;
        if !(1..=9).contains(&key_run) || chars.get(dash) != Some(&'-') {
            continue;
        }
        let digits = chars
            .iter()
            .skip(dash + 1)
            .take_while(|c| c.is_ascii_digit())
            .count();
        let end = dash + 1 + digits;
        if !(1..=9).contains(&digits) || alnum(chars.get(end)) {
            continue;
        }
        return chars.get(start..end).map(|s| s.iter().collect());
    }
    None
}

/// CRLF and lone CR as LF.
fn to_lf(body: &str) -> String {
    body.replace("\r\n", "\n").replace('\r', "\n")
}

/// Normalises template text for git: CRLF and CR become LF, NUL is removed and trailing blank
/// lines are dropped, with exactly one final newline kept when the text was not empty.
pub fn normalise_template_body(body: &str) -> String {
    let lf = to_lf(body).replace('\0', "");
    let trimmed = lf.trim_end_matches('\n');
    if trimmed.is_empty() {
        String::new()
    } else {
        format!("{trimmed}\n")
    }
}

/// Expands `{branch}`, `{ticket}` and `{date}`. A placeholder without a value expands to the
/// empty string; unknown `{...}` text is left as it is. Values are inserted literally (a value
/// containing `{branch}` is not expanded again).
pub fn render_commit_template(body: &str, ctx: &CommitTemplateContext) -> String {
    let ticket = ctx
        .ticket
        .clone()
        .or_else(|| ctx.branch.as_deref().and_then(ticket_from_branch));
    let values = [
        ("{branch}", ctx.branch.as_deref().unwrap_or("")),
        ("{ticket}", ticket.as_deref().unwrap_or("")),
        ("{date}", ctx.date.as_deref().unwrap_or("")),
    ];
    let mut out = String::with_capacity(body.len());
    let mut rest = body;
    while let Some(pos) = rest.find('{') {
        let (before, at) = rest.split_at(pos);
        out.push_str(before);
        if let Some((placeholder, value)) = values.iter().find(|(p, _)| at.starts_with(p)) {
            out.push_str(value);
            rest = at.get(placeholder.len()..).unwrap_or("");
        } else {
            out.push('{');
            rest = at.get(1..).unwrap_or("");
        }
    }
    out.push_str(rest);
    normalise_template_body(&out)
}

fn unknown_template(id: &str) -> AppError {
    invalid(
        Message::new(
            "error.settings.template-unknown",
            "There is no commit template \"{id}\".",
        )
        .with_param("id", js_prefix(id, 63)),
    )
}

fn read_options(repo: Option<&str>) -> SettingsReadOptions {
    SettingsReadOptions {
        repo: repo.map(str::to_owned),
    }
}

/// CRUD over `commit.templates` (TS `CommitTemplates`). Repository templates are layered on top
/// of the app templates: `list(Some(repo))` is the app list plus the repository's own templates,
/// which replace app templates with the same id. Writes with a `repo` only touch the
/// repository's own list.
#[derive(Debug, Clone)]
pub struct CommitTemplates {
    settings: Arc<SettingsService>,
}

impl CommitTemplates {
    /// Templates stored in `settings`.
    pub fn new(settings: Arc<SettingsService>) -> Self {
        Self { settings }
    }

    /// The templates in effect for `repo` (or the app templates).
    pub fn list(&self, repo: Option<&str>) -> Vec<CommitTemplate> {
        let app = self
            .settings
            .get(setting::COMMIT_TEMPLATES, &SettingsReadOptions::default());
        let Some(repo) = repo else {
            return app;
        };
        let own = self.own(Some(repo));
        if own.is_empty() {
            return app;
        }
        let ids: HashSet<&str> = own.iter().map(|t| t.id.as_str()).collect();
        let mut out: Vec<CommitTemplate> = app
            .into_iter()
            .filter(|t| !ids.contains(t.id.as_str()))
            .collect();
        out.extend(own);
        out
    }

    /// The default template for `repo`, if one is set and still exists.
    pub fn default_for(&self, repo: Option<&str>) -> Option<CommitTemplate> {
        let id = self
            .settings
            .get(setting::COMMIT_DEFAULT_TEMPLATE_ID, &read_options(repo))?;
        self.list(repo).into_iter().find(|t| t.id == id)
    }

    /// Adds or replaces (by name, ignoring case) a template in the app list, or in the
    /// repository's own list when `scope.repo` is set, and returns it. The id is derived from
    /// the name; a repository template with the name of an app template reuses its id and so
    /// overrides it. The body's line endings become LF.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` for an empty name (`error.settings.template-name`), an oversized body
    /// or more than 100 templates (`error.settings.invalid-value`); the errors of
    /// [`SettingsService::set`].
    pub async fn save(
        &self,
        name: &str,
        body: &str,
        scope: &SettingsWriteOptions,
    ) -> Result<CommitTemplate> {
        let name = js_trim(name);
        if name.is_empty() {
            return Err(invalid(Message::new(
                "error.settings.template-name",
                "A template needs a name.",
            )));
        }
        let repo = scope.repo.as_deref();
        let own = self.own(repo);
        let visible = self.list(repo);
        let lower = name.to_lowercase();
        let same = own
            .iter()
            .find(|t| t.name.to_lowercase() == lower)
            .or_else(|| visible.iter().find(|t| t.name.to_lowercase() == lower));
        let template = CommitTemplate {
            id: same.map_or_else(
                || unique_id(&slug(name, 40, "template"), &visible),
                |t| t.id.clone(),
            ),
            name: name.to_owned(),
            body: to_lf(body),
        };
        let mut next = own;
        match next.iter_mut().find(|t| t.id == template.id) {
            Some(existing) => *existing = template.clone(),
            None => next.push(template.clone()),
        }
        self.settings
            .set(setting::COMMIT_TEMPLATES, &next, scope)
            .await?;
        Ok(template)
    }

    /// Removes a template from the app list, or from the repository's own list (templates of
    /// the app list cannot be removed per repository). Clears the default when it was that one.
    /// An unknown id is a no-op.
    ///
    /// # Errors
    ///
    /// The errors of [`SettingsService::set`].
    pub async fn remove(&self, id: &str, scope: &SettingsWriteOptions) -> Result<()> {
        let repo = scope.repo.as_deref();
        let own = self.own(repo);
        if !own.iter().any(|t| t.id == id) {
            return Ok(());
        }
        let next: Vec<CommitTemplate> = own.into_iter().filter(|t| t.id != id).collect();
        self.settings
            .set(setting::COMMIT_TEMPLATES, &next, scope)
            .await?;
        let current = self
            .settings
            .get(setting::COMMIT_DEFAULT_TEMPLATE_ID, &read_options(repo));
        if current.as_deref() == Some(id) && self.default_for(repo).is_none() {
            return self
                .settings
                .set(setting::COMMIT_DEFAULT_TEMPLATE_ID, &None, scope)
                .await;
        }
        Ok(())
    }

    /// Makes `id` (or `None`: no template) the default template.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` (`error.settings.template-unknown`) for an id not in
    /// [`list`](Self::list); the errors of [`SettingsService::set`].
    pub async fn set_default(&self, id: Option<&str>, scope: &SettingsWriteOptions) -> Result<()> {
        if let Some(id) = id
            && !self.list(scope.repo.as_deref()).iter().any(|t| t.id == id)
        {
            return Err(unknown_template(id));
        }
        self.settings
            .set(
                setting::COMMIT_DEFAULT_TEMPLATE_ID,
                &id.map(str::to_owned),
                scope,
            )
            .await
    }

    /// The rendered text of template `id` (or of the default one when `id` is `None`) for the
    /// context; `""` when there is no default template.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` (`error.settings.template-unknown`) for an unknown id.
    pub fn render(
        &self,
        id: Option<&str>,
        ctx: &CommitTemplateContext,
        repo: Option<&str>,
    ) -> Result<String> {
        let template = match id {
            None => self.default_for(repo),
            Some(id) => self.list(repo).into_iter().find(|t| t.id == id),
        };
        match (template, id) {
            (Some(t), _) => Ok(render_commit_template(&t.body, ctx)),
            (None, None) => Ok(String::new()),
            (None, Some(id)) => Err(unknown_template(id)),
        }
    }

    /// The templates stored in the scope itself (the repository's, or the app's).
    fn own(&self, repo: Option<&str>) -> Vec<CommitTemplate> {
        let r = self
            .settings
            .get_resolved(setting::COMMIT_TEMPLATES, &read_options(repo));
        match repo {
            None => r.value,
            Some(_) if r.origin == SettingOrigin::Repo => r.value,
            Some(_) => Vec::new(),
        }
    }
}

/// `base`, or `base-2`, `base-3`, ... when taken.
fn unique_id(base: &str, existing: &[CommitTemplate]) -> String {
    let taken: HashSet<&str> = existing.iter().map(|t| t.id.as_str()).collect();
    let mut id = base.to_owned();
    let mut n = 2;
    while taken.contains(id.as_str()) {
        id = format!("{base}-{n}");
        n += 1;
    }
    id
}

#[cfg(test)]
#[path = "commit_templates_tests.rs"]
mod tests;
