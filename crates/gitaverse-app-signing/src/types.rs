//! Records of the signing service (port of `signing/types.ts`; F-049 signing setup, F-050 SSH
//! signing, F-054 badges). The JSON forms are those of TypeScript: `SigningConfig` is the
//! journaled parameter object of `signing.configure` and `SigningConfigureOutcome` its result.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// `gpg.format` values the service writes (TS `SigningFormat`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SigningFormat {
    /// GPG (`openpgp`).
    Openpgp,
    /// SSH keys (`ssh`).
    Ssh,
}

impl SigningFormat {
    /// The `gpg.format` value.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Openpgp => "openpgp",
            Self::Ssh => "ssh",
        }
    }
}

/// Where the configuration is written (TS `SigningScope`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SigningScope {
    /// The repository's `.git/config`.
    Local,
    /// The user's global config.
    Global,
}

impl SigningScope {
    /// `local` or `global`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Global => "global",
        }
    }
}

/// Input of `SigningService::configure`, also the parameters of the `signing.configure`
/// command (TS `SigningConfig`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SigningConfig {
    /// The signing format.
    pub format: SigningFormat,
    /// GPG key id/fingerprint, SSH public key file path, or a literal SSH public key.
    pub key: String,
    /// `gpg.program` (openpgp) or `gpg.ssh.program` (ssh); left untouched when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub program: Option<String>,
    /// `commit.gpgsign`.
    pub sign_commits: bool,
    /// `tag.gpgsign`.
    pub sign_tags: bool,
    /// The config scope written.
    pub scope: SigningScope,
    /// Additive: the value for `gpg.ssh.allowedSignersFile`. `SigningService::configure` fills
    /// in a default for SSH when git has none; the command writes it only when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allowed_signers_file: Option<String>,
}

/// What `signing.configure` records so it can be undone (TS `SigningConfigureOutcome`).
///
/// `previous` and `written` are JSON objects. TypeScript keeps them in the preset's write order;
/// here they are sorted by key, which is also the order the journal (a `serde_json::Value`)
/// stores them in, so the result survives the journal's round trip unchanged.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SigningConfigureOutcome {
    /// The scope written.
    pub scope: SigningScope,
    /// Value of every written key in `scope` before the command; `None` (`null`) when it was
    /// not set there.
    pub previous: BTreeMap<String, Option<String>>,
    /// Value of every written key after the command.
    pub written: BTreeMap<String, String>,
}

/// The code of a [`SigningProblem`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SigningProblemCode {
    /// Signing is wanted but GPG was not found.
    GpgMissing,
    /// Signing is enabled but `user.signingkey` is not set.
    NoSigningKey,
    /// The signing key is not in the GPG secret keyring.
    KeyNotInKeyring,
    /// SSH signing without `gpg.ssh.allowedSignersFile`.
    AllowedSignersNotConfigured,
    /// The configured allowed signers file does not exist.
    AllowedSignersFileMissing,
    /// `gpg.format` has a value git does not know.
    UnsupportedFormat,
}

/// A problem `status` found (TS `SigningProblem`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SigningProblem {
    /// What is wrong.
    pub code: SigningProblemCode,
    /// English description.
    pub message: String,
}

/// `gpg.format` as reported by `status` (TS `SigningFormat | 'x509' | 'unknown'`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SigningStatusFormat {
    /// GPG (the default).
    Openpgp,
    /// SSH keys.
    Ssh,
    /// X.509 (`gpgsm`): reported, not configurable here.
    X509,
    /// Any other value.
    Unknown,
}

/// Whether GPG is installed (TS `SigningStatus.gpg`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct GpgAvailability {
    /// gpg answered `--version`.
    pub available: bool,
    /// The first line of `gpg --version`.
    pub version: Option<String>,
}

/// The effective signing configuration of a repository and what is missing (TS
/// `SigningStatus`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SigningStatus {
    /// `gpg.format` (default `openpgp`).
    pub format: SigningStatusFormat,
    /// `user.signingkey`.
    pub signing_key: Option<String>,
    /// `commit.gpgsign`.
    pub sign_commits: bool,
    /// `tag.gpgsign`.
    pub sign_tags: bool,
    /// `gpg.program` (openpgp, x509) or `gpg.ssh.program` (ssh).
    pub program: Option<String>,
    /// `gpg.ssh.allowedSignersFile`.
    pub allowed_signers_file: Option<String>,
    /// GPG.
    pub gpg: GpgAvailability,
    /// What is missing.
    pub problems: Vec<SigningProblem>,
}

/// A public key file from `~/.ssh` (TS `SshPublicKey`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SshPublicKey {
    /// Absolute path of the `.pub` file.
    pub path: String,
    /// File name without `.pub`.
    pub name: String,
    /// `ssh-ed25519`, `ecdsa-sha2-nistp256`, `sk-ssh-ed25519@openssh.com`, `ssh-rsa`, ...
    #[serde(rename = "type")]
    pub key_type: String,
    /// Base64 key blob.
    pub key: String,
    /// The comment (may be empty).
    pub comment: String,
    /// `type key [comment]`, as accepted by `allowed_signers().add` and `user.signingkey`
    /// (`key::`).
    pub public_key: String,
    /// Absolute path of the private key next to the `.pub` file (the same name without
    /// `.pub`), when that file exists. Rust addition.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub private_key: Option<String>,
}

/// What a file given as one half of an SSH key pair turned out to be (Rust addition).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SshKeyFileKind {
    /// Nothing at that path.
    Missing,
    /// A relative path (after `~/` expansion).
    NotAbsolute,
    /// A directory or another non-file.
    NotAFile,
    /// An SSH private key (any PEM or OpenSSH format).
    PrivateKey,
    /// An SSH public key file.
    PublicKey,
    /// A public key line given instead of a path (no file was read).
    PublicKeyLine,
    /// A file that is not an SSH key.
    NotAKey,
    /// The file could not be read.
    Unreadable,
}

/// One checked half of an SSH key pair (Rust addition). Never holds file content.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SshKeyFileCheck {
    /// The resolved path (`~/` expanded), or the key line as given.
    pub path: String,
    /// What it is.
    pub kind: SshKeyFileKind,
    /// The key type of a public key (`ssh-ed25519`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_type: Option<String>,
    /// The comment of a public key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comment: Option<String>,
}

/// The two halves of an SSH key pair, checked (Rust addition, `signing.inspectSshKeyFiles`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SshKeyFiles {
    /// The private key, when one was given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub private_key: Option<SshKeyFileCheck>,
    /// The public key, when one was given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub public_key: Option<SshKeyFileCheck>,
    /// The file next to the public key without `.pub`, when it exists.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sibling_private: Option<String>,
    /// The file next to the private key with `.pub`, when it exists.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sibling_public: Option<String>,
    /// Whether the two halves are the same key; known only for an OpenSSH-format private key
    /// and a parseable public key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub same_key: Option<bool>,
}

/// One principal line of an allowed signers file (TS `AllowedSigner`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AllowedSigner {
    /// The principals (e-mail patterns).
    pub principals: Vec<String>,
    /// Raw options (`namespaces="git",valid-after="..."`), when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub options: Option<String>,
    /// The key type.
    pub key_type: String,
    /// The base64 key blob.
    pub key: String,
    /// The comment, when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comment: Option<String>,
    /// 1-based line number.
    pub line: usize,
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn signing_config_round_trips_the_ts_json_and_strips_unknown_fields() {
        let ts = json!({
            "format": "ssh", "key": "k.pub", "program": "ssh-keygen", "signCommits": true,
            "signTags": false, "scope": "global", "allowedSignersFile": "/s", "extra": 1
        });
        let cfg: SigningConfig = serde_json::from_value(ts).unwrap();
        assert_eq!(cfg.format, SigningFormat::Ssh);
        assert_eq!(cfg.allowed_signers_file.as_deref(), Some("/s"));
        assert_eq!(
            serde_json::to_string(&cfg).unwrap(),
            r#"{"format":"ssh","key":"k.pub","program":"ssh-keygen","signCommits":true,"signTags":false,"scope":"global","allowedSignersFile":"/s"}"#
        );
        let bare = SigningConfig {
            program: None,
            allowed_signers_file: None,
            ..cfg
        };
        assert!(!serde_json::to_string(&bare).unwrap().contains("program"));
    }

    #[test]
    fn the_outcome_round_trips_with_null_previous_values() {
        let out = SigningConfigureOutcome {
            scope: SigningScope::Local,
            previous: [
                ("gpg.format".to_owned(), None),
                ("user.signingkey".to_owned(), Some("OLD".to_owned())),
            ]
            .into_iter()
            .collect(),
            written: [
                ("gpg.format".to_owned(), "openpgp".to_owned()),
                ("user.signingkey".to_owned(), "NEW".to_owned()),
            ]
            .into_iter()
            .collect(),
        };
        let text = serde_json::to_string(&out).unwrap();
        assert_eq!(
            text,
            r#"{"scope":"local","previous":{"gpg.format":null,"user.signingkey":"OLD"},"written":{"gpg.format":"openpgp","user.signingkey":"NEW"}}"#
        );
        let back: SigningConfigureOutcome =
            serde_json::from_value(serde_json::to_value(&out).unwrap()).unwrap();
        assert_eq!(back, out);
        // The TS JSON (preset order) reads back the same.
        let ts: SigningConfigureOutcome = serde_json::from_str(
            r#"{"scope":"local","previous":{"user.signingkey":"OLD","gpg.format":null},"written":{"user.signingkey":"NEW","gpg.format":"openpgp"}}"#,
        )
        .unwrap();
        assert_eq!(ts, out);
    }

    #[test]
    fn status_and_records_use_the_ts_names() {
        let status = SigningStatus {
            format: SigningStatusFormat::X509,
            signing_key: None,
            sign_commits: false,
            sign_tags: true,
            program: None,
            allowed_signers_file: Some("~/s".into()),
            gpg: GpgAvailability {
                available: false,
                version: None,
            },
            problems: vec![SigningProblem {
                code: SigningProblemCode::AllowedSignersNotConfigured,
                message: "m".into(),
            }],
        };
        assert_eq!(
            serde_json::to_value(&status).unwrap(),
            json!({
                "format": "x509", "signingKey": null, "signCommits": false, "signTags": true,
                "program": null, "allowedSignersFile": "~/s",
                "gpg": { "available": false, "version": null },
                "problems": [{ "code": "allowedSignersNotConfigured", "message": "m" }]
            })
        );
        let key = SshPublicKey {
            path: "/p".into(),
            name: "id".into(),
            key_type: "ssh-ed25519".into(),
            key: "AAAA".into(),
            comment: String::new(),
            public_key: "ssh-ed25519 AAAA".into(),
            private_key: None,
        };
        assert!(
            serde_json::to_value(&key)
                .unwrap()
                .get("privateKey")
                .is_none()
        );
        let with_private = SshPublicKey {
            private_key: Some("/p/id".into()),
            ..key.clone()
        };
        assert_eq!(
            serde_json::to_value(&with_private).unwrap()["privateKey"],
            json!("/p/id")
        );
        assert_eq!(
            serde_json::to_value(SshKeyFileKind::PublicKeyLine).unwrap(),
            json!("publicKeyLine")
        );
        assert_eq!(
            serde_json::to_value(&key).unwrap()["type"],
            json!("ssh-ed25519")
        );
        assert_eq!(
            serde_json::to_value(&key).unwrap()["publicKey"],
            json!("ssh-ed25519 AAAA")
        );
        assert_eq!(SigningFormat::Openpgp.as_str(), "openpgp");
        assert_eq!(SigningScope::Global.as_str(), "global");
    }
}
