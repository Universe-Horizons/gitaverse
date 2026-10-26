//! Issue operations of the Azure DevOps provider, backed by Azure Boards work items (port of
//! `issues.ts`): WIQL for listing, the work item batch API for details, JSON Patch for create
//! and update.
//!
//! Mapping: issue number = work item id; state from the work item's state category; labels =
//! `System.Tags`; one assignee (`System.AssignedTo`); the description is rich text (HTML) on
//! the wire and plain text in the port.

use std::collections::HashMap;
use std::sync::PoisonError;

use gitaverse_hosting_common::js::{encode_uri_component, utf16_len};
use gitaverse_hosting_common::json::{JsonExt, JsonObject};
use gitaverse_kernel::{AppError, BoxFuture, CallOptions, Result};
use gitaverse_ports::{
    HostedIssue, HostedIssuePatch, HostedIssueQuery, HostedIssueSpec, HostedIssueState,
    HostedIssueStateFilter, HostedPage, HostedRepoId, HostingIssues, HttpMethod,
};
use serde_json::{Value, json};

use crate::api::{
    bad_response, clamp_per_page, decode_skip, encode_skip, invalid, not_found, precondition,
};
use crate::json::text_to_html;
use crate::mappers::map_work_item;
use crate::provider::{AzureProvider, scoped};
use crate::remote_path::{AzureLocation, project_url};
use crate::transport::AzureRequest;
use crate::util::{integral_f64, js_trim};

/// Work item types tried, in order, when creating an issue (Basic, Agile, Scrum, CMMI).
pub(crate) const PREFERRED_ISSUE_TYPES: [&str; 4] =
    ["Issue", "User Story", "Product Backlog Item", "Requirement"];
const MAX_TITLE: usize = 255;
const MAX_BATCH: usize = 200;
const JSON_PATCH: &str = "application/json-patch+json";

/// Escapes a WIQL string literal (single quotes double up).
pub(crate) fn wiql_string(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

/// The WIQL of an issue listing; every user-supplied value is a quoted literal.
pub(crate) fn build_wiql(q: &HostedIssueQuery) -> String {
    let mut clauses = vec!["[System.TeamProject] = @project".to_owned()];
    match q.state.unwrap_or(HostedIssueStateFilter::Open) {
        HostedIssueStateFilter::Open => {
            clauses.push("[System.StateCategory] IN ('Proposed', 'InProgress')".to_owned());
        }
        HostedIssueStateFilter::Closed => {
            clauses
                .push("[System.StateCategory] IN ('Resolved', 'Completed', 'Removed')".to_owned());
        }
        HostedIssueStateFilter::All => {}
    }
    let who = |field: &str, value: &str| {
        if value.to_lowercase() == "@me" {
            format!("{field} = @Me")
        } else {
            format!("{field} = {}", wiql_string(value))
        }
    };
    if let Some(assignee) = &q.assignee {
        clauses.push(who("[System.AssignedTo]", assignee));
    }
    if let Some(author) = &q.author {
        clauses.push(who("[System.CreatedBy]", author));
    }
    for label in &q.labels {
        clauses.push(format!("[System.Tags] CONTAINS {}", wiql_string(label)));
    }
    if let Some(search) = q.search.as_deref().map(js_trim).filter(|s| !s.is_empty()) {
        clauses.push(format!("[System.Title] CONTAINS {}", wiql_string(search)));
    }
    format!(
        "SELECT [System.Id] FROM WorkItems WHERE {} ORDER BY [System.ChangedDate] DESC",
        clauses.join(" AND ")
    )
}

fn valid_issue_number(n: u64) -> Result<u64> {
    if n > 0 {
        Ok(n)
    } else {
        Err(invalid(
            "hosting.azure.issueNumber",
            "An issue number must be a positive integer.",
        ))
    }
}

fn too_many_assignees() -> AppError {
    invalid(
        "hosting.azure.assignees",
        "An Azure DevOps work item has exactly one assignee.",
    )
}

/// The one assignee of a list: `Ok(None)` for an absent list, `""` for an empty one (clears
/// the field), the login for one entry.
fn assignee_of(assignees: Option<&[String]>) -> Result<Option<String>> {
    match assignees {
        None => Ok(None),
        Some([]) => Ok(Some(String::new())),
        Some([one]) => Ok(Some(one.clone())),
        Some(_) => Err(too_many_assignees()),
    }
}

fn add_op(field: &str, value: impl Into<Value>) -> Value {
    json!({ "op": "add", "path": format!("/fields/{field}"), "value": value.into() })
}

fn as_issue(json: &JsonObject, loc: &AzureLocation) -> Result<HostedIssue> {
    map_work_item(json, loc).ok_or_else(|| bad_response("work item"))
}

impl AzureProvider {
    async fn fetch_item(&self, loc: &AzureLocation, n: u64, c: &CallOptions) -> Result<JsonObject> {
        let req = AzureRequest::get(format!("{}/_apis/wit/workitems/{n}", project_url(loc)));
        let r = self.api.object(&req, c).await?;
        // A work item id is collection-wide; one of another project is "not found" here.
        if map_work_item(&r, loc).is_none() {
            return Err(not_found(&format!("work item {n}")));
        }
        Ok(r)
    }

    async fn issue_type(&self, loc: &AzureLocation, c: &CallOptions) -> Result<String> {
        let key = format!("{}/{}", loc.collection_url, loc.project).to_lowercase();
        let cached = self
            .issue_types
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&key)
            .cloned();
        if let Some(cached) = cached {
            return Ok(cached);
        }
        let req = AzureRequest::get(format!("{}/_apis/wit/workitemtypes", project_url(loc)));
        let r = self.api.object(&req, c).await?;
        let names: Vec<&str> = r
            .objects("value")
            .into_iter()
            .filter_map(|t| t.str("name"))
            .collect();
        let Some(chosen) = PREFERRED_ISSUE_TYPES
            .iter()
            .find(|p| names.contains(p))
            .map(|p| (*p).to_owned())
        else {
            return Err(precondition(
                "hosting.azure.noIssueType",
                "noIssueType",
                "The project has no work item type that can be used as an issue.",
            ));
        };
        let mut cache = self
            .issue_types
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if cache.len() > 64 {
            cache.clear();
        }
        cache.insert(key, chosen.clone());
        Ok(chosen)
    }

    /// The state name to use when closing (`Completed`/`Resolved`) or reopening
    /// (`Proposed`/`InProgress`).
    async fn state_for(
        &self,
        loc: &AzureLocation,
        work_item_type: &str,
        target: HostedIssueState,
        c: &CallOptions,
    ) -> Result<String> {
        let req = AzureRequest::get(format!(
            "{}/_apis/wit/workitemtypes/{}/states",
            project_url(loc),
            encode_uri_component(work_item_type)
        ));
        let r = self.api.object(&req, c).await?;
        let states = r.objects("value");
        let order = match target {
            HostedIssueState::Closed => ["Completed", "Resolved"],
            HostedIssueState::Open => ["Proposed", "InProgress"],
        };
        for category in order {
            let hit = states.iter().find(|s| s.str("category") == Some(category));
            if let Some(name) = hit.and_then(|h| h.str("name")) {
                return Ok(name.to_owned());
            }
        }
        Err(precondition(
            "hosting.azure.noState",
            "noState",
            match target {
                HostedIssueState::Closed => "The work item type has no closing state.",
                HostedIssueState::Open => "The work item type has no opening state.",
            },
        )
        .with_detail("type", work_item_type))
    }

    async fn list_issues(
        &self,
        repo: &HostedRepoId,
        query: &HostedIssueQuery,
        c: &CallOptions,
    ) -> Result<HostedPage<HostedIssue>> {
        let loc = self.api.loc(repo)?;
        let skip = decode_skip(query.page.cursor.as_deref())?;
        let per_page = clamp_per_page(query.page.per_page) as usize;
        let req = AzureRequest::new(
            HttpMethod::Post,
            format!("{}/_apis/wit/wiql", project_url(&loc)),
        )
        .query("$top", skip + per_page + 1)
        .json(json!({ "query": build_wiql(query) }))
        // A read, despite the verb.
        .idempotent(true);
        let q = self.api.object(&req, c).await?;
        // Ids keep their JSON form for the batch request; matching uses their numeric value.
        let ids: Vec<(Value, f64)> = q
            .objects("workItems")
            .into_iter()
            .filter_map(|w| {
                let id = w.get("id")?;
                id.as_f64().map(|n| (id.clone(), n))
            })
            .collect();
        let page_ids: Vec<&(Value, f64)> = ids.iter().skip(skip).take(per_page).collect();
        let next_cursor = (ids.len() > skip + per_page).then(|| encode_skip(skip + per_page));
        let mut items: Vec<HostedIssue> = Vec::new();
        for chunk in page_ids.chunks(MAX_BATCH) {
            let body: Vec<Value> = chunk.iter().map(|(v, _)| v.clone()).collect();
            let batch_req = AzureRequest::new(
                HttpMethod::Post,
                format!("{}/_apis/wit/workitemsbatch", loc.collection_url),
            )
            .json(json!({ "ids": body }))
            .idempotent(true);
            let b = self.api.object(&batch_req, c).await?;
            let mut by_id: HashMap<u64, HostedIssue> = HashMap::new();
            for w in b.objects("value") {
                if let Some(issue) = map_work_item(w, &loc) {
                    by_id.insert(issue.number, issue);
                }
            }
            for (_, id) in chunk {
                let key = integral_f64(*id).and_then(|n| u64::try_from(n).ok());
                if let Some(issue) = key.and_then(|k| by_id.get(&k)) {
                    items.push(issue.clone());
                }
            }
        }
        Ok(HostedPage { items, next_cursor })
    }

    async fn get_issue(
        &self,
        repo: &HostedRepoId,
        number: u64,
        c: &CallOptions,
    ) -> Result<HostedIssue> {
        let loc = self.api.loc(repo)?;
        let n = valid_issue_number(number)?;
        let item = self.fetch_item(&loc, n, c).await?;
        as_issue(&item, &loc)
    }

    async fn create_issue(
        &self,
        repo: &HostedRepoId,
        spec: &HostedIssueSpec,
        c: &CallOptions,
    ) -> Result<HostedIssue> {
        let loc = self.api.loc(repo)?;
        let title = js_trim(&spec.title);
        if title.is_empty() {
            return Err(invalid("hosting.azure.title", "An issue needs a title."));
        }
        if utf16_len(title) > MAX_TITLE {
            return Err(invalid(
                "hosting.azure.titleLength",
                "An issue title is at most 255 characters.",
            )
            .with_detail("length", utf16_len(title)));
        }
        let assignee = assignee_of(Some(&spec.assignees))?;
        let work_item_type = self.issue_type(&loc, c).await?;
        let mut ops = vec![add_op("System.Title", title)];
        if !spec.body.is_empty() {
            ops.push(add_op("System.Description", text_to_html(&spec.body)));
        }
        if !spec.labels.is_empty() {
            ops.push(add_op("System.Tags", spec.labels.join("; ")));
        }
        if let Some(a) = assignee.filter(|a| !a.is_empty()) {
            ops.push(add_op("System.AssignedTo", a));
        }
        let mut req = AzureRequest::new(
            HttpMethod::Post,
            format!(
                "{}/_apis/wit/workitems/${}",
                project_url(&loc),
                encode_uri_component(&work_item_type)
            ),
        )
        .json(Value::Array(ops))
        .idempotent(false);
        req.content_type = Some(JSON_PATCH);
        let r = self.api.object(&req, c).await?;
        as_issue(&r, &loc)
    }

    async fn update_issue(
        &self,
        repo: &HostedRepoId,
        number: u64,
        patch: &HostedIssuePatch,
        c: &CallOptions,
    ) -> Result<HostedIssue> {
        let loc = self.api.loc(repo)?;
        let n = valid_issue_number(number)?;
        if let Some(title) = &patch.title {
            let t = js_trim(title);
            if t.is_empty() || utf16_len(t) > MAX_TITLE {
                return Err(invalid(
                    "hosting.azure.title",
                    "An issue title must have 1 to 255 characters.",
                ));
            }
        }
        let assignee = assignee_of(patch.assignees.as_deref())?;
        let current = self.fetch_item(&loc, n, c).await?;
        let mut ops: Vec<Value> = Vec::new();
        if let Some(title) = &patch.title {
            ops.push(add_op("System.Title", js_trim(title)));
        }
        if let Some(body) = &patch.body {
            ops.push(add_op("System.Description", text_to_html(body)));
        }
        if let Some(labels) = &patch.labels {
            ops.push(add_op("System.Tags", labels.join("; ")));
        }
        if let Some(a) = assignee {
            ops.push(add_op("System.AssignedTo", a));
        }
        if let Some(target) = patch.state {
            let existing = map_work_item(&current, &loc);
            if existing.map(|e| e.state) != Some(target) {
                let work_item_type = current
                    .obj("fields")
                    .and_then(|f| f.str("System.WorkItemType"))
                    .unwrap_or("Issue");
                let state = self.state_for(&loc, work_item_type, target, c).await?;
                ops.push(add_op("System.State", state));
            }
        }
        if ops.is_empty() {
            return as_issue(&current, &loc);
        }
        let mut req = AzureRequest::new(
            HttpMethod::Patch,
            format!("{}/_apis/wit/workitems/{n}", project_url(&loc)),
        )
        .json(Value::Array(ops))
        // `add` of a field value is repeatable.
        .idempotent(true);
        req.content_type = Some(JSON_PATCH);
        let r = self.api.object(&req, c).await?;
        as_issue(&r, &loc)
    }
}

impl HostingIssues for AzureProvider {
    fn list<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        query: &'a HostedIssueQuery,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedPage<HostedIssue>>> {
        Box::pin(async move { scoped!(self.api, opts, |c| self.list_issues(repo, query, c)) })
    }

    fn get<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        number: u64,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedIssue>> {
        Box::pin(async move { scoped!(self.api, opts, |c| self.get_issue(repo, number, c)) })
    }

    fn create<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        spec: &'a HostedIssueSpec,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedIssue>> {
        Box::pin(async move { scoped!(self.api, opts, |c| self.create_issue(repo, spec, c)) })
    }

    fn update<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        number: u64,
        patch: &'a HostedIssuePatch,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedIssue>> {
        Box::pin(async move {
            scoped!(self.api, opts, |c| self
                .update_issue(repo, number, patch, c))
        })
    }
}
