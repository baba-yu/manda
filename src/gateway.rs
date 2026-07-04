use std::sync::Arc;

use chrono::Utc;
use rmcp::{
    ErrorData as McpError, ServerHandler,
    handler::server::{router::tool::ToolRouter, wrapper::Parameters},
    model::*,
    schemars, tool, tool_handler, tool_router,
};
use serde_json::{Value, json};
use tokio::sync::Mutex;
use uuid::Uuid;

use crate::{
    mandate::{self, Access, Mandate},
    store::{self, Store},
};

/// Origins that carry commit authority. An agent's own output is
/// deliberately absent: agents hold no commit authority.
const COMMIT_ORIGINS: [&str; 4] = [
    "user_origin",
    "user_approved",
    "user_modified",
    "user_rejected",
];

#[derive(Clone)]
pub struct Gateway {
    store: Arc<Mutex<Store>>,
    tool_router: ToolRouter<Gateway>,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct AppendArgs {
    /// Raw event content to capture (a message, a tool result, an observation).
    pub content: String,
    /// Event kind, e.g. "user_message", "assistant_message", "tool_result".
    pub kind: Option<String>,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct ProposeArgs {
    /// Scope the candidate targets, e.g. "notes" or "project/alpha".
    pub scope: String,
    /// What kind of record this proposes to be, e.g. "fact", "preference", "decision".
    pub kind: String,
    /// The proposed content.
    pub content: String,
    /// Where this came from: a source message, a document, an inference.
    pub provenance: Option<String>,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct CommitArgs {
    /// The id of a previously proposed candidate.
    pub candidate_id: String,
    /// Who authorizes this commit: "user_origin", "user_approved",
    /// "user_modified", or "user_rejected".
    pub origin: String,
    /// Optional note from the principal, e.g. the modification applied.
    pub note: Option<String>,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct ReadArgs {
    /// Scope to read from. Omit to read across all scopes.
    pub scope: Option<String>,
    /// Free-text filter over committed content.
    pub query: Option<String>,
}

fn ok(value: Value) -> Result<CallToolResult, McpError> {
    Ok(CallToolResult::success(vec![ContentBlock::text(
        serde_json::to_string_pretty(&value).unwrap_or_else(|_| value.to_string()),
    )]))
}

fn deny(reason: &str) -> Result<CallToolResult, McpError> {
    Ok(CallToolResult::error(vec![ContentBlock::text(
        json!({ "denied": true, "reason": reason }).to_string(),
    )]))
}

fn internal(e: impl std::fmt::Display) -> McpError {
    McpError::internal_error(e.to_string(), None)
}

#[tool_router]
impl Gateway {
    pub fn new(data_dir: std::path::PathBuf) -> anyhow::Result<Self> {
        Ok(Self {
            store: Arc::new(Mutex::new(Store::new(data_dir)?)),
            tool_router: Self::tool_router(),
        })
    }

    fn audit(&self, store: &Store, tool: &str, detail: Value) {
        let entry = json!({
            "ts": Utc::now(),
            "tool": tool,
            "detail": detail,
        });
        if let Err(e) = store.append(store::AUDIT, &entry) {
            tracing::warn!("audit append failed: {e}");
        }
    }

    fn load_mandates(&self, store: &Store) -> Result<Vec<Mandate>, McpError> {
        let raw = store.read_all(store::MANDATES).map_err(internal)?;
        raw.into_iter()
            .map(|v| serde_json::from_value(v).map_err(internal))
            .collect()
    }

    #[tool(
        description = "Capture a raw event into the append lane. Appending is not committing: nothing captured here becomes truth by itself."
    )]
    async fn memory_append(
        &self,
        Parameters(args): Parameters<AppendArgs>,
    ) -> Result<CallToolResult, McpError> {
        let store = self.store.lock().await;
        let id = format!("evt-{}", Uuid::new_v4());
        let event = json!({
            "id": id,
            "ts": Utc::now(),
            "kind": args.kind.unwrap_or_else(|| "event".into()),
            "content": args.content,
        });
        store.append(store::EVENTS, &event).map_err(internal)?;
        self.audit(&store, "memory_append", json!({ "id": id }));
        ok(json!({ "appended": id, "lane": "events" }))
    }

    #[tool(
        description = "Propose a candidate record for a scope. Candidates carry no authority; they wait for the principal to commit or discard them."
    )]
    async fn memory_propose(
        &self,
        Parameters(args): Parameters<ProposeArgs>,
    ) -> Result<CallToolResult, McpError> {
        let store = self.store.lock().await;
        let id = format!("cand-{}", Uuid::new_v4());
        let candidate = json!({
            "id": id,
            "ts": Utc::now(),
            "scope": args.scope,
            "kind": args.kind,
            "content": args.content,
            "provenance": args.provenance,
            "status": "candidate",
        });
        store.append(store::CANDIDATES, &candidate).map_err(internal)?;
        self.audit(&store, "memory_propose", json!({ "id": id, "scope": candidate["scope"] }));
        ok(json!({
            "proposed": id,
            "lane": "candidates",
            "note": "a candidate is not truth; it becomes committed only through memory_commit under an active write mandate",
        }))
    }

    #[tool(
        description = "Promote a candidate to the committed lane. Requires a principal-side origin and an active write mandate covering the candidate's scope. Committed records are append-only and immutable."
    )]
    async fn memory_commit(
        &self,
        Parameters(args): Parameters<CommitArgs>,
    ) -> Result<CallToolResult, McpError> {
        let store = self.store.lock().await;

        if !COMMIT_ORIGINS.contains(&args.origin.as_str()) {
            self.audit(&store, "memory_commit", json!({ "denied": "origin", "origin": args.origin }));
            return deny(
                "origin carries no commit authority; agents cannot commit their own output. \
                 Valid origins: user_origin, user_approved, user_modified, user_rejected.",
            );
        }

        let candidates = store.read_all(store::CANDIDATES).map_err(internal)?;
        let Some(candidate) = candidates.iter().find(|c| c["id"] == args.candidate_id.as_str())
        else {
            return deny("no such candidate");
        };

        let committed = store.read_all(store::COMMITTED).map_err(internal)?;
        if committed.iter().any(|c| c["candidate_id"] == args.candidate_id.as_str()) {
            return deny("candidate is already committed; committed records are immutable — propose and commit a superseding record instead");
        }

        let scope = candidate["scope"].as_str().unwrap_or_default().to_string();
        let mandates = self.load_mandates(&store)?;
        let Some(m) = mandate::find_active(&mandates, &scope, Access::Write, Utc::now()) else {
            self.audit(&store, "memory_commit", json!({ "denied": "mandate", "scope": scope }));
            return deny(&format!(
                "no active write mandate covers scope '{scope}'. Mandates are granted \
                 out-of-band by the principal (append to mandates.jsonl); by design they \
                 cannot be created through this interface."
            ));
        };

        let id = format!("com-{}", Uuid::new_v4());
        let record = json!({
            "id": id,
            "candidate_id": args.candidate_id,
            "scope": scope,
            "kind": candidate["kind"],
            "content": candidate["content"],
            "provenance": candidate["provenance"],
            "origin": args.origin,
            "note": args.note,
            "mandate_id": m.id,
            "committed_at": Utc::now(),
        });
        store.append(store::COMMITTED, &record).map_err(internal)?;
        self.audit(
            &store,
            "memory_commit",
            json!({ "id": id, "candidate_id": args.candidate_id, "scope": scope, "origin": args.origin, "mandate_id": m.id }),
        );
        ok(json!({ "committed": id, "lane": "committed", "under_mandate": m.id }))
    }

    #[tool(
        description = "Read from the committed lane. Returns a reconnection result: at most 3 surfaced records, with the rest reported as suppressed rather than silently dropped."
    )]
    async fn memory_read(
        &self,
        Parameters(args): Parameters<ReadArgs>,
    ) -> Result<CallToolResult, McpError> {
        const SURFACE_CAP: usize = 3;
        let store = self.store.lock().await;
        let committed = store.read_all(store::COMMITTED).map_err(internal)?;

        let matches: Vec<&Value> = committed
            .iter()
            .rev() // most recent first
            .filter(|c| match &args.scope {
                Some(s) => {
                    let cs = c["scope"].as_str().unwrap_or_default();
                    cs == s || cs.starts_with(&format!("{s}/"))
                }
                None => true,
            })
            .filter(|c| match &args.query {
                Some(q) => c["content"]
                    .as_str()
                    .unwrap_or_default()
                    .to_lowercase()
                    .contains(&q.to_lowercase()),
                None => true,
            })
            .collect();

        let surfaced: Vec<&&Value> = matches.iter().take(SURFACE_CAP).collect();
        let suppressed = matches.len().saturating_sub(surfaced.len());
        self.audit(
            &store,
            "memory_read",
            json!({ "scope": args.scope, "query": args.query, "surfaced": surfaced.len(), "suppressed": suppressed }),
        );
        ok(json!({
            "surfaced": surfaced,
            "suppressed_count": suppressed,
            "deferred_count": 0,
            "reason": format!("surfacing is capped at {SURFACE_CAP} records; refine scope or query to reach suppressed records"),
        }))
    }

    #[tool(
        description = "List mandates and their current status. Read-only transparency: this interface can inspect authority but never grant it."
    )]
    async fn mandate_list(&self) -> Result<CallToolResult, McpError> {
        let store = self.store.lock().await;
        let now = Utc::now();
        let mandates = self.load_mandates(&store)?;
        let listed: Vec<Value> = mandates
            .iter()
            .map(|m| {
                json!({
                    "id": m.id,
                    "scope": m.scope,
                    "access": m.access,
                    "expires_at": m.expires_at,
                    "active": m.is_active(now),
                })
            })
            .collect();
        ok(json!({ "mandates": listed, "now": now }))
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for Gateway {
    fn get_info(&self) -> ServerInfo {
        ServerInfo::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::from_build_env())
            .with_protocol_version(ProtocolVersion::V_2024_11_05)
            .with_instructions(
                "manda is a consent and commit-authority gateway for agent memory. \
                 Raw events go to memory_append. Anything you infer or extract goes to \
                 memory_propose as a candidate. Candidates become durable only via \
                 memory_commit, which requires a principal-side origin and an active \
                 write mandate; you cannot grant mandates from here. memory_read returns \
                 at most 3 surfaced records by design."
                    .to_string(),
            )
    }
}
