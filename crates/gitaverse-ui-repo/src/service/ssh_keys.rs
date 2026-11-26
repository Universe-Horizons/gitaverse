//! The SSH keys of the profile editor (F-141): the keys of `~/.ssh` (`signing.listSshKeys`)
//! and what the two halves of a key pair are (`signing.inspectSshKeyFiles`). Neither answer
//! holds file content; paths are user data and are never logged.

use gitaverse_api::NoParams;
use gitaverse_api_local::methods::{SigningInspectSshKeyFiles, SigningListSshKeys};
use gitaverse_api_local::{
    SigningInspectSshKeyFilesParams, SshKeyDto, SshKeyFileCheckDto, SshKeyFileKindDto,
    SshKeyFilesDto,
};
use gitaverse_kernel::CallOptions;
use gitaverse_ui_model::{
    BridgeResult, SshKeyChoice, SshKeyFileCheck, SshKeyFileKind, SshKeyFiles,
};

use super::{RepoService, bridge_error};

/// A key of `~/.ssh` as the editor's key list shows it.
pub(crate) fn ssh_key_choice(k: &SshKeyDto) -> SshKeyChoice {
    SshKeyChoice {
        name: k.name.clone(),
        key_type: k.key_type.clone(),
        comment: k.comment.clone(),
        public_key: k.path.clone(),
        private_key: k.private_key.clone(),
    }
}

/// One checked half.
pub(crate) fn ssh_key_file_check(c: &SshKeyFileCheckDto) -> SshKeyFileCheck {
    SshKeyFileCheck {
        path: c.path.clone(),
        kind: match c.kind {
            SshKeyFileKindDto::Missing => SshKeyFileKind::Missing,
            SshKeyFileKindDto::NotAbsolute => SshKeyFileKind::NotAbsolute,
            SshKeyFileKindDto::NotAFile => SshKeyFileKind::NotAFile,
            SshKeyFileKindDto::PrivateKey => SshKeyFileKind::PrivateKey,
            SshKeyFileKindDto::PublicKey => SshKeyFileKind::PublicKey,
            SshKeyFileKindDto::PublicKeyLine => SshKeyFileKind::PublicKeyLine,
            SshKeyFileKindDto::NotAKey => SshKeyFileKind::NotAKey,
            SshKeyFileKindDto::Unreadable => SshKeyFileKind::Unreadable,
        },
        key_type: c.key_type.clone(),
        comment: c.comment.clone(),
    }
}

/// Both checked halves.
pub(crate) fn ssh_key_files(f: &SshKeyFilesDto) -> SshKeyFiles {
    SshKeyFiles {
        private_key: f.private_key.as_ref().map(ssh_key_file_check),
        public_key: f.public_key.as_ref().map(ssh_key_file_check),
        sibling_private: f.sibling_private.clone(),
        sibling_public: f.sibling_public.clone(),
        same_key: f.same_key,
    }
}

impl RepoService {
    /// The SSH keys of `~/.ssh`, each with the private key next to it when there is one.
    ///
    /// # Errors
    ///
    /// The core's error.
    pub async fn ssh_keys(&self, o: &CallOptions) -> BridgeResult<Vec<SshKeyChoice>> {
        let s = self.scoped(None, o);
        let r = self
            .client
            .call::<SigningListSshKeys>(NoParams {}, &s.opts)
            .await
            .map_err(|e| {
                tracing::debug!(code = e.code.as_str(), "ui.repo.sshKeysFailed");
                bridge_error(&e)
            })?;
        Ok(r.keys.iter().map(ssh_key_choice).collect())
    }

    /// What the two halves of an SSH key pair are, and the files next to them.
    ///
    /// # Errors
    ///
    /// The core's error.
    pub async fn inspect_ssh_key_files(
        &self,
        private_key: Option<String>,
        public_key: Option<String>,
        o: &CallOptions,
    ) -> BridgeResult<SshKeyFiles> {
        let s = self.scoped(None, o);
        let r = self
            .client
            .call::<SigningInspectSshKeyFiles>(
                SigningInspectSshKeyFilesParams {
                    private_key,
                    public_key,
                },
                &s.opts,
            )
            .await
            .map_err(|e| {
                tracing::debug!(code = e.code.as_str(), "ui.repo.sshKeyCheckFailed");
                bridge_error(&e)
            })?;
        Ok(ssh_key_files(&r))
    }
}
