//! The list of hosts a credential was approved for, persisted so `forget_all` still works after
//! a restart. Only non-secret attributes are stored: never a password or token. Port of
//! `remembered-hosts.ts`.

use std::sync::Arc;

use gitaverse_kernel::{AppError, CallOptions, ErrorCode, Message, Result};
use gitaverse_ports::DocumentStorePort;
use serde::Serialize;
use serde_json::{Map, Value};

/// Document name in the [`DocumentStorePort`].
pub const REMEMBERED_HOSTS_DOCUMENT: &str = "credentials/remembered-hosts";

/// One remembered credential, without its secret (the type has no field for one).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RememberedHost {
    /// `https`, `ssh`, ...
    pub protocol: String,
    /// Host name with `:port`.
    pub host: String,
    /// Path, when the credential had one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// The account, when the credential had one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
}

impl RememberedHost {
    /// An entry for `protocol://host` without path and username.
    pub fn new(protocol: impl Into<String>, host: impl Into<String>) -> Self {
        Self {
            protocol: protocol.into(),
            host: host.into(),
            path: None,
            username: None,
        }
    }

    fn to_value(&self) -> Value {
        let mut object = Map::new();
        object.insert("protocol".to_owned(), Value::from(self.protocol.as_str()));
        object.insert("host".to_owned(), Value::from(self.host.as_str()));
        if let Some(path) = &self.path {
            object.insert("path".to_owned(), Value::from(path.as_str()));
        }
        if let Some(username) = &self.username {
            object.insert("username".to_owned(), Value::from(username.as_str()));
        }
        Value::Object(object)
    }
}

const MAX_ENTRIES: usize = 10_000;
const MAX_RETRIES: usize = 8;

/// Reads the persisted document defensively: anything malformed is dropped, never failed on.
fn parse_entries(doc: &Value) -> Vec<RememberedHost> {
    let Some(raw) = doc.get("entries").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut out: Vec<RememberedHost> = Vec::new();
    for item in raw {
        let Some(item) = item.as_object() else {
            continue;
        };
        let text = |key: &str| {
            item.get(key)
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
        };
        let (Some(protocol), Some(host)) = (text("protocol"), text("host")) else {
            continue;
        };
        let entry = RememberedHost {
            protocol: protocol.to_owned(),
            host: host.to_owned(),
            path: text("path").map(str::to_owned),
            username: text("username").map(str::to_owned),
        };
        if out.contains(&entry) {
            continue;
        }
        out.push(entry);
        if out.len() >= MAX_ENTRIES {
            break;
        }
    }
    out
}

fn document(entries: &[RememberedHost]) -> Value {
    let mut object = Map::new();
    object.insert("version".to_owned(), Value::from(1));
    object.insert(
        "entries".to_owned(),
        Value::Array(entries.iter().map(RememberedHost::to_value).collect()),
    );
    Value::Object(object)
}

/// Persisted remembered-hosts list. Changes are optimistic read-modify-write cycles retried on
/// `Stale`, so two processes adding hosts concurrently both win.
#[derive(Clone)]
pub struct RememberedHosts {
    store: Arc<dyn DocumentStorePort>,
}

impl std::fmt::Debug for RememberedHosts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RememberedHosts").finish_non_exhaustive()
    }
}

impl RememberedHosts {
    /// A list kept in `store` under [`REMEMBERED_HOSTS_DOCUMENT`].
    pub fn new(store: Arc<dyn DocumentStorePort>) -> Self {
        Self { store }
    }

    /// Every remembered entry, oldest first.
    ///
    /// # Errors
    ///
    /// `Cancelled`, and the store's `ParseError` / `Io`.
    pub async fn list(&self, opts: &CallOptions) -> Result<Vec<RememberedHost>> {
        opts.cancel.check()?;
        let read = self.store.read(REMEMBERED_HOSTS_DOCUMENT, opts).await?;
        Ok(read.map(|d| parse_entries(&d.doc)).unwrap_or_default())
    }

    /// Adds `entry` (a duplicate is ignored).
    ///
    /// # Errors
    ///
    /// `Cancelled`, `Stale` when the document keeps changing, and the store's errors.
    pub async fn add(&self, entry: &RememberedHost, opts: &CallOptions) -> Result<()> {
        self.mutate(
            |list| {
                if !list.contains(entry) {
                    list.push(entry.clone());
                }
            },
            opts,
        )
        .await
    }

    /// Removes the entries matching `matches`.
    ///
    /// # Errors
    ///
    /// As [`add`](Self::add).
    pub async fn remove(
        &self,
        matches: impl Fn(&RememberedHost) -> bool,
        opts: &CallOptions,
    ) -> Result<()> {
        self.mutate(|list| list.retain(|e| !matches(e)), opts).await
    }

    /// Removes every entry.
    ///
    /// # Errors
    ///
    /// As [`add`](Self::add).
    pub async fn clear(&self, opts: &CallOptions) -> Result<()> {
        self.mutate(Vec::clear, opts).await
    }

    async fn mutate(
        &self,
        change: impl Fn(&mut Vec<RememberedHost>),
        opts: &CallOptions,
    ) -> Result<()> {
        for _ in 0..MAX_RETRIES {
            opts.cancel.check()?;
            let read = self.store.read(REMEMBERED_HOSTS_DOCUMENT, opts).await?;
            let before = read
                .as_ref()
                .map(|d| parse_entries(&d.doc))
                .unwrap_or_default();
            let mut after = before.clone();
            change(&mut after);
            if after == before && (read.is_some() || after.is_empty()) {
                return Ok(());
            }
            let doc = document(&after);
            match self
                .store
                .write(
                    REMEMBERED_HOSTS_DOCUMENT,
                    &doc,
                    read.map(|d| d.version),
                    opts,
                )
                .await
            {
                Ok(_) => return Ok(()),
                Err(e) if e.code() == ErrorCode::Stale => {}
                Err(e) => return Err(e),
            }
        }
        Err(AppError::new(
            ErrorCode::Stale,
            Message::new(
                "error.credentials.rememberedHostsBusy",
                "The remembered hosts list keeps changing; try again.",
            ),
        ))
    }
}

#[cfg(test)]
#[path = "remembered_hosts_tests.rs"]
mod tests;
