//! Shared plumbing of the Azure DevOps provider (port of `api.ts`): call scopes (deadline and
//! cancellation), location resolution, JSON helpers, paging cursors and the lookups several
//! features need (current user, collection id, project ids, identity resolution).

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use gitaverse_hosting_common::js::encode_uri_component;
use gitaverse_hosting_common::json::{JsonExt, JsonObject};
use gitaverse_kernel::{
    AppError, CallOptions, CancellationToken, ErrorCode, LinkedToken, Message, Result, TimeoutToken,
};
use gitaverse_ports::{
    ClockPort, HostedPage, HostedPageQuery, HostedRepoId, HostedUser, ProviderContext,
};
use serde_json::Value;
use url::Url;

use crate::mappers::{MapEnv, map_user};
use crate::remote_path::{
    AZURE_HOST, AzureLocation, is_azure_cloud_host, locate, normalize_host_name, trim_base,
};
use crate::transport::{AzureReply, AzureRequest, AzureTransport, RetryPolicy};

/// Pages a continuation-token listing may span before it is cut off.
pub(crate) const MAX_CONTINUATION_PAGES: usize = 50;
/// Items a continuation-token listing may collect before it is cut off.
pub(crate) const MAX_CONTINUATION_ITEMS: usize = 10_000;
/// Largest page the port allows.
pub(crate) const MAX_PER_PAGE: u32 = 100;
/// Page size when the caller does not say.
pub(crate) const DEFAULT_PER_PAGE: u32 = 30;

/// Whether `s` is a GUID (Azure identity and repository ids), any case.
pub(crate) fn is_guid(s: &str) -> bool {
    let groups: Vec<&str> = s.split('-').collect();
    let lengths = [8, 4, 4, 4, 12];
    groups.len() == lengths.len()
        && groups
            .iter()
            .zip(lengths)
            .all(|(g, n)| g.len() == n && g.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// Clamps a requested page size to 1..=100 (30 when absent).
pub(crate) fn clamp_per_page(per_page: Option<u32>) -> u32 {
    per_page.map_or(DEFAULT_PER_PAGE, |n| n.clamp(1, MAX_PER_PAGE))
}

/// Encodes an offset cursor (`skip:<n>`), opaque to callers.
pub(crate) fn encode_skip(n: usize) -> String {
    format!("skip:{n}")
}

/// Decodes a cursor made by [`encode_skip`] (`^skip:\d{1,9}$`).
///
/// # Errors
///
/// `InvalidArgument` for anything else.
pub(crate) fn decode_skip(cursor: Option<&str>) -> Result<usize> {
    let Some(cursor) = cursor.filter(|c| !c.is_empty()) else {
        return Ok(0);
    };
    let digits = cursor
        .strip_prefix("skip:")
        .filter(|d| (1..=9).contains(&d.len()) && d.bytes().all(|b| b.is_ascii_digit()));
    match digits.and_then(|d| d.parse::<usize>().ok()) {
        Some(n) => Ok(n),
        None => Err(
            invalid("hosting.azure.cursor", "The page cursor is not valid.")
                .with_detail("cursor", cursor),
        ),
    }
}

/// Slices an in-memory list into one page with an offset cursor.
///
/// # Errors
///
/// `InvalidArgument` for a foreign cursor.
pub(crate) fn slice_by_cursor<T>(all: Vec<T>, q: &HostedPageQuery) -> Result<HostedPage<T>> {
    let skip = decode_skip(q.cursor.as_deref())?;
    let per_page = clamp_per_page(q.per_page) as usize;
    let total = all.len();
    let items = all.into_iter().skip(skip).take(per_page).collect();
    let next = skip + per_page;
    Ok(HostedPage {
        items,
        next_cursor: (next < total).then(|| encode_skip(next)),
    })
}

/// `InvalidArgument` with a message key.
pub(crate) fn invalid(key: &'static str, fallback: &'static str) -> AppError {
    AppError::new(ErrorCode::InvalidArgument, Message::new(key, fallback))
}

/// `PreconditionFailed` with a machine-readable `reason`.
pub(crate) fn precondition(
    key: &'static str,
    reason: &'static str,
    fallback: impl Into<std::borrow::Cow<'static, str>>,
) -> AppError {
    AppError::new(ErrorCode::PreconditionFailed, Message::new(key, fallback))
        .with_detail("reason", reason)
}

/// `Unsupported` naming the missing feature.
pub(crate) fn unsupported(feature: &'static str, fallback: &'static str) -> AppError {
    AppError::new(
        ErrorCode::Unsupported,
        Message::new("hosting.azure.unsupported", fallback),
    )
    .with_detail("feature", feature)
}

/// `ParseError` for a response that does not have the documented shape.
pub(crate) fn bad_response(what: &str) -> AppError {
    AppError::new(
        ErrorCode::ParseError,
        Message::new(
            "hosting.azure.badResponse",
            "Azure DevOps returned an unexpected response ({what}).",
        )
        .with_param("what", what),
    )
}

/// `NotFound` for something the response proves does not exist.
pub(crate) fn not_found(what: &str) -> AppError {
    AppError::new(
        ErrorCode::NotFound,
        Message::new("hosting.azure.notFound", "{what} was not found.").with_param("what", what),
    )
    .with_detail("what", what)
}

/// What `connectionData` tells about the caller and the collection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Connection {
    pub(crate) user_id: String,
    pub(crate) user: HostedUser,
    pub(crate) instance_id: String,
}

/// One public call's cancellation scope: the caller's token and deadline linked once, so
/// retries and multi-step operations share the budget.
pub(crate) struct Scope {
    opts: CallOptions,
    link: LinkedToken,
    _timer: Option<TimeoutToken>,
}

impl Scope {
    /// The options every step of the call uses (the linked token, no per-step deadline).
    pub(crate) fn opts(&self) -> &CallOptions {
        &self.opts
    }

    /// `result`, with an error replaced by the scope's cancellation reason when the scope was
    /// cancelled (a timeout surfaces as `Timeout`, not as the failure it caused).
    pub(crate) fn finish<T>(self, result: Result<T>) -> Result<T> {
        match result {
            Err(e) => Err(self.link.reason().unwrap_or(e)),
            ok => ok,
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The provider's shared state; one per connection.
pub(crate) struct AzureApi {
    pub(crate) transport: AzureTransport,
    clock: Arc<dyn ClockPort>,
    /// API root: the base URL of a self-hosted server, `https://dev.azure.com` otherwise.
    pub(crate) root: String,
    pub(crate) env: MapEnv,
    /// Azure DevOps Services (not a server).
    pub(crate) cloud: bool,
    me: Mutex<HashMap<String, Connection>>,
}

impl AzureApi {
    /// The API of the connection `ctx`.
    pub(crate) fn new(ctx: &ProviderContext, retry: RetryPolicy) -> Self {
        let cloud = is_azure_cloud_host(&ctx.host) && ctx.base_url.is_none();
        let root = trim_base(ctx.base_url.as_deref().unwrap_or("https://dev.azure.com")).to_owned();
        let env = MapEnv {
            host: if is_azure_cloud_host(&ctx.host) {
                AZURE_HOST.to_owned()
            } else {
                normalize_host_name(&ctx.host)
            },
            root: root.clone(),
        };
        Self {
            transport: AzureTransport {
                http: Arc::clone(&ctx.http),
                clock: Arc::clone(&ctx.clock),
                token: Arc::clone(&ctx.token),
                retry,
            },
            clock: Arc::clone(&ctx.clock),
            root,
            env,
            cloud,
            me: Mutex::new(HashMap::new()),
        }
    }

    /// Opens the scope of one public call: `o.timeout` and `o.cancel` are linked once.
    ///
    /// # Errors
    ///
    /// The cancellation reason when the call is already cancelled (or its deadline is zero).
    pub(crate) fn scope(&self, o: &CallOptions) -> Result<Scope> {
        let timer = o
            .timeout
            .map(|t| CancellationToken::with_timeout(&*self.clock, t));
        let link = match &timer {
            Some(t) => CancellationToken::linked(&[&o.cancel, t.token()]),
            None => CancellationToken::linked(&[&o.cancel]),
        };
        let opts = CallOptions {
            cancel: link.token().clone(),
            priority: o.priority,
            timeout: None,
            correlation_id: o.correlation_id.clone(),
        };
        link.check()?;
        Ok(Scope {
            opts,
            link,
            _timer: timer,
        })
    }

    /// The location of `id`.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` when the owner is not `<org>/<project>`.
    pub(crate) fn loc(&self, id: &HostedRepoId) -> Result<AzureLocation> {
        locate(id, &self.root).ok_or_else(|| {
            invalid(
                "hosting.azure.owner",
                "An Azure DevOps repository owner must be \"<organization>/<project>\".",
            )
            .with_detail("owner", id.owner.as_str())
        })
    }

    /// Performs a request.
    ///
    /// # Errors
    ///
    /// The transport's errors.
    pub(crate) async fn send(&self, req: &AzureRequest, o: &CallOptions) -> Result<AzureReply> {
        self.transport.request(req, o).await
    }

    fn bad_body(req: &AzureRequest) -> AppError {
        let path = Url::parse(&req.url).map_or_else(|_| req.url.clone(), |u| u.path().to_owned());
        bad_response(&format!("{} {path}", req.method.as_str()))
    }

    /// Performs a request and parses a JSON object body.
    ///
    /// # Errors
    ///
    /// The transport's errors; `ParseError` when the body is not a JSON object.
    pub(crate) async fn object(&self, req: &AzureRequest, o: &CallOptions) -> Result<JsonObject> {
        let reply = self.transport.request(req, o).await?;
        match reply.json() {
            Some(Value::Object(body)) => Ok(body),
            _ => Err(Self::bad_body(req)),
        }
    }

    /// Collects the `value` array of a GET listing that Azure pages with continuation tokens:
    /// the next token comes in the `x-ms-continuationtoken` header (or a `continuationToken`
    /// body field) and goes back as the `continuationToken` query parameter. Bounded by
    /// [`MAX_CONTINUATION_PAGES`] and [`MAX_CONTINUATION_ITEMS`]; a repeated token ends the
    /// walk.
    ///
    /// # Errors
    ///
    /// The transport's errors; `ParseError` when a page is not a JSON object.
    pub(crate) async fn values(
        &self,
        req: AzureRequest,
        o: &CallOptions,
    ) -> Result<Vec<JsonObject>> {
        let mut out: Vec<JsonObject> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        let base_query = req.query.clone();
        let mut req = req;
        let mut page = 0;
        loop {
            let reply = self.transport.request(&req, o).await?;
            let Some(Value::Object(mut body)) = reply.json() else {
                return Err(Self::bad_body(&req));
            };
            let next = reply
                .headers
                .get("x-ms-continuationtoken")
                .cloned()
                .or_else(|| body.str("continuationToken").map(str::to_owned));
            if let Some(Value::Array(values)) = body.remove("value") {
                out.extend(values.into_iter().filter_map(|v| match v {
                    Value::Object(o) => Some(o),
                    _ => None,
                }));
            }
            let Some(next) = next.filter(|n| !n.is_empty() && !seen.contains(n)) else {
                break;
            };
            if page + 1 >= MAX_CONTINUATION_PAGES || out.len() >= MAX_CONTINUATION_ITEMS {
                tracing::warn!(
                    pages = page + 1,
                    items = out.len(),
                    "azure.paging.truncated"
                );
                break;
            }
            seen.insert(next.clone());
            req.query.clone_from(&base_query);
            req.query.push(("continuationToken".to_owned(), next));
            page += 1;
        }
        out.truncate(MAX_CONTINUATION_ITEMS);
        Ok(out)
    }

    /// The caller's identity and the collection's instance id (cached per collection URL).
    ///
    /// # Errors
    ///
    /// `AuthFailed` without a token or for the anonymous identity; `ParseError` for malformed
    /// connection data; the transport's errors.
    pub(crate) async fn connection(
        &self,
        collection_url: &str,
        o: &CallOptions,
    ) -> Result<Connection> {
        if let Some(cached) = lock(&self.me).get(collection_url) {
            return Ok(cached.clone());
        }
        if !self.transport.has_token(o).await? {
            return Err(AppError::new(
                ErrorCode::AuthFailed,
                Message::new(
                    "hosting.azure.anonymous",
                    "Azure DevOps needs a personal access token or sign-in.",
                ),
            ));
        }
        let req = AzureRequest::get(format!("{collection_url}/_apis/connectionData"))
            .api_version("7.1-preview");
        let r = self.object(&req, o).await?;
        let authenticated = r.obj("authenticatedUser");
        let id = authenticated.and_then(|a| a.str("id"));
        let descriptor = authenticated
            .and_then(|a| a.str("subjectDescriptor").or_else(|| a.str("descriptor")))
            .unwrap_or_default();
        let account = authenticated
            .and_then(|a| a.obj("properties"))
            .and_then(|p| p.obj("Account"))
            .and_then(|a| a.str("$value"));
        let display = authenticated.and_then(|a| {
            a.str("customDisplayName")
                .or_else(|| a.str("providerDisplayName"))
        });
        // The anonymous identity (S-1-0-0) comes back for a token the service does not honour.
        let Some(id) =
            id.filter(|id| !descriptor.ends_with("S-1-0-0") && !id.starts_with("00000000-"))
        else {
            return Err(AppError::new(
                ErrorCode::AuthFailed,
                Message::new(
                    "hosting.azure.anonymous",
                    "Azure DevOps did not accept the credentials.",
                ),
            ));
        };
        let mut identity = JsonObject::new();
        if let Some(login) = account.or(display) {
            identity.insert("uniqueName".into(), Value::from(login));
        }
        if let Some(display) = display {
            identity.insert("displayName".into(), Value::from(display));
        }
        let user = map_user(Some(&identity)).ok_or_else(|| bad_response("connectionData"))?;
        let conn = Connection {
            user_id: id.to_owned(),
            user,
            instance_id: r.str("instanceId").unwrap_or_default().to_owned(),
        };
        let mut cache = lock(&self.me);
        if cache.len() > 16 {
            cache.clear();
        }
        cache.insert(collection_url.to_owned(), conn.clone());
        Ok(conn)
    }

    /// The id of a project (needed to create and fork repositories).
    ///
    /// # Errors
    ///
    /// The transport's errors; `ParseError` without an id.
    pub(crate) async fn project_id(
        &self,
        collection_url: &str,
        project: &str,
        o: &CallOptions,
    ) -> Result<String> {
        let req = AzureRequest::get(format!(
            "{collection_url}/_apis/projects/{}",
            encode_uri_component(project)
        ));
        let r = self.object(&req, o).await?;
        r.str("id")
            .map(str::to_owned)
            .ok_or_else(|| bad_response("project"))
    }

    /// Resolves a reviewer or assignee login to an identity id: a GUID is used as is; anything
    /// else must match a sign-in name or display name exactly (case-insensitively) in the
    /// identity picker.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` (`details.login`) when nobody matches; the transport's errors.
    pub(crate) async fn identity_id(
        &self,
        collection_url: &str,
        org: &str,
        login: &str,
        o: &CallOptions,
    ) -> Result<String> {
        if is_guid(login) {
            return Ok(login.to_owned());
        }
        let base = if self.cloud {
            format!("https://vssps.dev.azure.com/{}", encode_uri_component(org))
        } else {
            collection_url.to_owned()
        };
        let req = AzureRequest::get(format!("{base}/_apis/identities"))
            .query("searchFilter", "General")
            .query("filterValue", login)
            .api_version("7.1-preview.1");
        let r = self.object(&req, o).await?;
        let want = login.to_lowercase();
        for e in r.objects("value") {
            let account = e
                .obj("properties")
                .and_then(|p| p.obj("Account"))
                .and_then(|a| a.str("$value"));
            let names = [
                account,
                e.str("providerDisplayName"),
                e.str("customDisplayName"),
            ];
            if let Some(id) = e.str("id")
                && names.iter().flatten().any(|n| n.to_lowercase() == want)
            {
                return Ok(id.to_owned());
            }
        }
        Err(AppError::new(
            ErrorCode::InvalidArgument,
            Message::new(
                "hosting.azure.unknownUser",
                "No Azure DevOps user matches \"{login}\".",
            )
            .with_param("login", login),
        )
        .with_detail("login", login))
    }
}
