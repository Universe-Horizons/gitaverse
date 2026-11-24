//! Folders without git (F-028): the template catalogue (`init.templates`), creating a
//! repository in a folder (`init.create`) and remembering a folder in the recent list.

use std::path::Path;

use gitaverse_api::methods::AppstateSet;
use gitaverse_api::{AppstateSetParams, ErrorDto, NoParams, RecentsOp};
use gitaverse_api_local::methods::{InitCreate, InitTemplates as InitTemplatesMethod};
use gitaverse_api_local::{InitCreateParams, LicenceParam, ReadmeParam};
use gitaverse_kernel::CallOptions;
use gitaverse_ui_model::{
    BridgeResult, InitDone, InitError, InitField, InitRequest, InitTemplates,
};

use super::{RepoService, bridge_error, render_message};

/// The dialog field the issue path of an `error.api.invalidParams` names.
fn issue_field(path: &str) -> Option<InitField> {
    let is = |name: &str| path == name || path.starts_with(&format!("{name}."));
    if is("initialBranch") {
        Some(InitField::Branch)
    } else if is("gitignoreTemplates") {
        Some(InitField::Gitignore)
    } else if is("licence") {
        Some(InitField::Licence)
    } else {
        None
    }
}

/// A failed `init.create` as the dialog shows it: the rendered message at the field it belongs
/// to (`None` for errors of no field: git missing, permissions, anything else).
pub(crate) fn init_error(e: &ErrorDto) -> InitError {
    let message = render_message(&e.message);
    let field = match e.message.key.as_str() {
        "local.init.unknownGitignore" => Some(InitField::Gitignore),
        "local.init.unknownLicence" => Some(InitField::Licence),
        "error.api.invalidParams" => {
            let issues = e.details.get("issues").and_then(|v| v.as_array());
            let found = issues.into_iter().flatten().find_map(|issue| {
                let field = issue_field(issue.get("path")?.as_str()?)?;
                let text = issue.get("message")?.as_str()?;
                Some((field, text.to_owned()))
            });
            if let Some((field, text)) = found {
                return InitError::at(field, format!("This is not valid: {text}"));
            }
            None
        }
        // git's own refusal of the initial branch ("invalid initial branch name").
        _ if message.to_ascii_lowercase().contains("branch name") => Some(InitField::Branch),
        _ => None,
    };
    InitError { field, message }
}

impl RepoService {
    /// The template catalogue of `init.create`.
    ///
    /// # Errors
    ///
    /// The core's error.
    pub async fn init_templates(&self, o: &CallOptions) -> BridgeResult<InitTemplates> {
        let s = self.scoped(None, o);
        let t = self
            .client
            .call::<InitTemplatesMethod>(NoParams {}, &s.opts)
            .await
            .map_err(|e| bridge_error(&e))?;
        Ok(InitTemplates {
            gitignore: t.gitignore,
            licences: t.licences,
        })
    }

    /// Creates a repository in `r.path` and writes the chosen templates (existing files are
    /// left untouched); the new repository is remembered in the recent list.
    ///
    /// # Errors
    ///
    /// The core's error, mapped to the dialog field it belongs to (an unknown template, an
    /// invalid branch name).
    pub async fn init_repository(
        &self,
        r: &InitRequest,
        o: &CallOptions,
    ) -> Result<InitDone, InitError> {
        if !Path::new(&r.path).is_absolute() {
            return Err(InitError::general(format!(
                "Not an absolute path: {}",
                r.path
            )));
        }
        let s = self.scoped(None, o);
        let done = self
            .client
            .call::<InitCreate>(
                InitCreateParams {
                    path: r.path.clone(),
                    bare: None,
                    initial_branch: r.initial_branch.clone(),
                    gitignore_templates: (!r.gitignore.is_empty()).then(|| r.gitignore.clone()),
                    licence: r.licence.clone().map(LicenceParam::Id),
                    readme: Some(ReadmeParam::Flag(r.readme)),
                },
                &s.opts,
            )
            .await
            .map_err(|e| {
                tracing::debug!(
                    code = e.code.as_str(),
                    key = e.message.key.as_str(),
                    "ui.repo.initFailed"
                );
                init_error(&e)
            })?;
        Ok(InitDone {
            path: done.info.worktree.unwrap_or_else(|| r.path.clone()),
            created: done.created,
            skipped: done.skipped,
        })
    }

    /// Records `path` in the recent list (a folder without git, as opening a repository does).
    pub async fn remember_folder(&self, path: &str, o: &CallOptions) {
        let s = self.scoped(None, o);
        let touched = self
            .client
            .call::<AppstateSet>(
                AppstateSetParams::Recents {
                    op: RecentsOp::Touch,
                    path: path.to_owned(),
                    alias: None,
                },
                &s.opts,
            )
            .await;
        if let Err(e) = touched {
            tracing::debug!(code = e.code.as_str(), "ui.repo.recentsTouchFailed");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn issue_paths_name_their_fields() {
        assert_eq!(issue_field("initialBranch"), Some(InitField::Branch));
        assert_eq!(
            issue_field("gitignoreTemplates.0"),
            Some(InitField::Gitignore)
        );
        assert_eq!(issue_field("licence.id"), Some(InitField::Licence));
        assert_eq!(issue_field("path"), None);
        assert_eq!(issue_field("licences"), None);
    }
}
