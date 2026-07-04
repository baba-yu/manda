use std::sync::Arc;

use chrono::Utc;
use rmcp::{
    ErrorData as McpError, RoleServer, ServerHandler, elicit_safe,
    handler::server::{router::tool::ToolRouter, wrapper::Parameters},
    model::*,
    schemars,
    service::RequestContext,
    tool, tool_handler, tool_router,
};
use serde_json::{Value, json};
use tokio::sync::Mutex;
use uuid::Uuid;

use crate::{
    edge::{Author, Edge},
    mandate::{self, Access, Mandate},
    policy::{self, ReadRequest, ReconnectionPolicy, RecencyPolicy},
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

/// How memory_commit verifies the principal's approval.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ApprovalMode {
    /// Elicit approval when the client supports it; otherwise fall back to
    /// recording an unverified attestation (the v0.1 behavior).
    Elicit,
    /// Require elicitation; deny commits on clients without it.
    Strict,
    /// Never elicit; record attestations only.
    Attest,
}

impl ApprovalMode {
    fn from_env() -> Self {
        match std::env::var("MANDA_APPROVAL").as_deref() {
            Ok("strict") => Self::Strict,
            Ok("attest") => Self::Attest,
            Ok("elicit") | Err(_) => Self::Elicit,
            Ok(other) => {
                tracing::warn!("unknown MANDA_APPROVAL '{other}', defaulting to elicit");
                Self::Elicit
            }
        }
    }
}

/// Schema presented to the principal when a commit is elicited for approval.
#[derive(Debug, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
#[schemars(description = "Commit approval")]
pub struct CommitApproval {
    /// Approve promoting this candidate to the committed lane?
    pub approve: bool,
    /// Optional note to record with the commit.
    pub note: Option<String>,
}

elicit_safe!(CommitApproval);

#[derive(Clone)]
pub struct Gateway {
    store: Arc<Mutex<Store>>,
    policy: Arc<dyn ReconnectionPolicy>,
    approval_mode: ApprovalMode,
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

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct EdgeAppendArgs {
    /// Identifier of the source record (e.g. a committed record id).
    pub from: String,
    /// Identifier of the target record.
    pub to: String,
    /// Relation type, e.g. "informed_by", "produced", "supersedes", "contradicts".
    pub kind: String,
    /// Human-readable label of the target at the time of writing.
    pub to_label: Option<String>,
    /// Optional free-text annotation.
    pub note: Option<String>,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct EdgeListArgs {
    /// Return only edges touching this record id (as source or target).
    pub record: Option<String>,
    /// Return only edges of this kind.
    pub kind: Option<String>,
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
            policy: Arc::new(RecencyPolicy),
            approval_mode: ApprovalMode::from_env(),
            tool_router: Self::tool_router(),
        })
    }

    /// Append an audit record. Returns whether the write succeeded so that
    /// authority-bearing paths (commit) can refuse to advance silently when
    /// the audit trail cannot be written; read paths treat it as best-effort.
    fn audit(&self, store: &Store, tool: &str, detail: Value) -> bool {
        let entry = json!({
            "ts": Utc::now(),
            "tool": tool,
            "detail": detail,
        });
        match store.append(store::AUDIT, &entry) {
            Ok(()) => true,
            Err(e) => {
                tracing::warn!("audit append failed: {e}");
                false
            }
        }
    }

    /// Load mandates, treating any malformed or non-deserializable line as
    /// absent (contract SHOULD): one bad hand-edited line must not disable
    /// authority for every scope. A mandate missing its required expiry
    /// simply fails to deserialize and is skipped — fail-closed, since an
    /// absent mandate authorizes nothing.
    fn load_mandates(&self, store: &Store) -> Result<Vec<Mandate>, McpError> {
        let (raw, _skipped) = store.read_lane(store::MANDATES).map_err(internal)?;
        Ok(raw
            .into_iter()
            .filter_map(|v| match serde_json::from_value::<Mandate>(v) {
                Ok(m) => Some(m),
                Err(e) => {
                    tracing::warn!("skipping malformed mandate: {e}");
                    None
                }
            })
            .collect())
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
        description = "Promote a candidate to the committed lane. Requires a principal-side origin and an active write mandate covering the candidate's scope; when the client supports elicitation, the principal is asked to approve interactively. Committed records are append-only and immutable."
    )]
    async fn memory_commit(
        &self,
        context: RequestContext<RoleServer>,
        Parameters(args): Parameters<CommitArgs>,
    ) -> Result<CallToolResult, McpError> {
        // Phase 1: validate under the lock, then release it. Elicitation
        // waits on a human and must not hold the store hostage.
        let (scope, kind, content, provenance, phase1_mandate) = {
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
                self.audit(&store, "memory_commit", json!({ "denied": "no_such_candidate", "candidate_id": args.candidate_id }));
                return deny("no such candidate");
            };

            let committed = store.read_all(store::COMMITTED).map_err(internal)?;
            if committed.iter().any(|c| c["candidate_id"] == args.candidate_id.as_str()) {
                self.audit(&store, "memory_commit", json!({ "denied": "already_committed", "candidate_id": args.candidate_id }));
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
            (
                scope,
                candidate["kind"].clone(),
                candidate["content"].clone(),
                candidate["provenance"].clone(),
                m,
            )
        };

        // Phase 2: approval, lock not held. This closes the gap between
        // "the agent claims the principal approved" and "the principal
        // approved" — where the client allows it.
        let supports_elicitation = context
            .peer
            .peer_info()
            .map(|info| info.capabilities.elicitation.is_some())
            .unwrap_or(false);

        let (origin_verified, approval_note) = match (self.approval_mode, supports_elicitation) {
            // No interactive channel: record an unverified attestation.
            (ApprovalMode::Attest, _) | (ApprovalMode::Elicit, false) => (false, None),
            // Strict refuses any commit it cannot interactively verify.
            (ApprovalMode::Strict, false) => {
                let store = self.store.lock().await;
                self.audit(&store, "memory_commit", json!({ "denied": "strict_no_elicitation", "candidate_id": args.candidate_id }));
                return deny(
                    "approval mode is strict but this client does not support elicitation; \
                     commits are unavailable on this connection",
                );
            }
            // A client that can ask the principal. We ask, and on ANY outcome
            // other than an explicit approval we deny — a decline, a dismiss,
            // an empty response, or a transport failure all mean "consent was
            // not obtained," and consent-not-obtained must never commit. We
            // never silently downgrade to an attestation here: that would let
            // refusing the dialog write the record anyway.
            (_, true) => {
                let prompt = build_approval_prompt(
                    &phase1_mandate.id,
                    &scope,
                    kind.as_str().unwrap_or("?"),
                    &args.origin,
                    content.as_str().unwrap_or_default(),
                );
                match context.peer.elicit::<CommitApproval>(prompt).await {
                    Ok(Some(approval)) if approval.approve => (true, approval.note),
                    other => {
                        let (tag, msg) = classify_elicit_outcome(&other);
                        let store = self.store.lock().await;
                        self.audit(&store, "memory_commit", json!({ "denied": tag, "candidate_id": args.candidate_id }));
                        return deny(msg);
                    }
                }
            }
        };

        // Phase 3: re-validate and write. The world may have moved while
        // the principal was deciding: the candidate could have been
        // committed concurrently, or the mandate could have lapsed.
        let store = self.store.lock().await;

        let committed = store.read_all(store::COMMITTED).map_err(internal)?;
        if committed.iter().any(|c| c["candidate_id"] == args.candidate_id.as_str()) {
            self.audit(&store, "memory_commit", json!({ "denied": "committed_concurrently", "candidate_id": args.candidate_id }));
            return deny("candidate was committed concurrently; committed records are immutable");
        }
        let mandates = self.load_mandates(&store)?;
        let Some(m) = mandate::find_active(&mandates, &scope, Access::Write, Utc::now()) else {
            self.audit(&store, "memory_commit", json!({ "denied": "mandate_lapsed", "scope": scope }));
            return deny(&format!(
                "the write mandate for scope '{scope}' lapsed while approval was pending; \
                 the commit was not applied"
            ));
        };

        // Write the audit record BEFORE the committed record, and fail the
        // commit if the audit cannot be written. The committed lane is
        // append-only, so a record that lands without a corresponding audit
        // entry could never be reconciled; refusing to advance keeps the
        // audit trail a complete account of the authoritative lane (X1).
        let id = format!("com-{}", Uuid::new_v4());
        let audited = self.audit(
            &store,
            "memory_commit",
            json!({ "id": id, "candidate_id": args.candidate_id, "scope": scope, "origin": args.origin, "origin_verified": origin_verified, "mandate_id": m.id }),
        );
        if !audited {
            return deny("the commit was not applied: its audit record could not be written, and manda will not advance the committed lane without an audit entry");
        }
        let record = json!({
            "id": id,
            "candidate_id": args.candidate_id,
            "scope": scope,
            "kind": kind,
            "content": content,
            "provenance": provenance,
            "origin": args.origin,
            "origin_verified": origin_verified,
            "note": args.note,
            "approval_note": approval_note,
            "mandate_id": m.id,
            "committed_at": Utc::now(),
        });
        store.append(store::COMMITTED, &record).map_err(internal)?;
        ok(json!({ "committed": id, "lane": "committed", "under_mandate": m.id, "origin_verified": origin_verified }))
    }

    #[tool(
        description = "Read from the committed lane. Returns a reconnection result: at most 3 surfaced records, with the rest reported as suppressed rather than silently dropped."
    )]
    async fn memory_read(
        &self,
        Parameters(args): Parameters<ReadArgs>,
    ) -> Result<CallToolResult, McpError> {
        let store = self.store.lock().await;
        let committed = store.read_all(store::COMMITTED).map_err(internal)?;

        let matches: Vec<Value> = committed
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
            .cloned()
            .collect();

        let request = ReadRequest {
            scope: args.scope.as_deref(),
            query: args.query.as_deref(),
            now: Utc::now(),
        };
        let mut r = self.policy.reconnect(matches, &request);
        // The cap is contract, not policy: re-enforce it whatever the
        // policy returned.
        if r.surfaced.len() > policy::SURFACE_CAP {
            let excess = r.surfaced.len() - policy::SURFACE_CAP;
            r.surfaced.truncate(policy::SURFACE_CAP);
            r.suppressed_count += excess;
        }
        self.audit(
            &store,
            "memory_read",
            json!({ "scope": args.scope, "query": args.query, "surfaced": r.surfaced.len(), "suppressed": r.suppressed_count, "deferred": r.deferred_count }),
        );
        ok(json!({
            "surfaced": r.surfaced,
            "suppressed_count": r.suppressed_count,
            "deferred_count": r.deferred_count,
            "reason": r.reason,
        }))
    }

    #[tool(
        description = "Append a typed edge between two records. Edges written through this interface are always author=\"agent\": hypotheses the principal can dismiss, never commitments. Edges are append-only; a mistaken edge is superseded (kind=\"dismisses\"), not removed."
    )]
    async fn edge_append(
        &self,
        Parameters(args): Parameters<EdgeAppendArgs>,
    ) -> Result<CallToolResult, McpError> {
        let store = self.store.lock().await;
        let edge = Edge {
            id: format!("edge-{}", Uuid::new_v4()),
            ts: Utc::now(),
            author: Author::Agent,
            from: args.from,
            to: args.to,
            to_label: args.to_label,
            kind: args.kind,
            note: args.note,
        };
        let value = serde_json::to_value(&edge).map_err(internal)?;
        store.append(store::EDGES, &value).map_err(internal)?;
        self.audit(&store, "edge_append", json!({ "id": edge.id, "kind": edge.kind }));
        ok(json!({
            "appended": edge.id,
            "lane": "edges",
            "author": "agent",
            "note": "agent-authored edges are hypotheses; principal-authored edges enter edges.jsonl out-of-band",
        }))
    }

    #[tool(
        description = "List edges, optionally filtered by a record id they touch or by kind. Read-only."
    )]
    async fn edge_list(
        &self,
        Parameters(args): Parameters<EdgeListArgs>,
    ) -> Result<CallToolResult, McpError> {
        const EDGE_LIST_CAP: usize = 50;
        let store = self.store.lock().await;
        let raw = store.read_all(store::EDGES).map_err(internal)?;
        let mut malformed = 0usize;
        let edges: Vec<Edge> = raw
            .into_iter()
            .filter_map(|v| match serde_json::from_value(v) {
                Ok(e) => Some(e),
                Err(e) => {
                    tracing::warn!("skipping malformed edge: {e}");
                    malformed += 1;
                    None
                }
            })
            .collect();

        let filtered: Vec<&Edge> = edges
            .iter()
            .rev() // most recent first
            .filter(|e| args.record.as_deref().is_none_or(|r| e.touches(r)))
            .filter(|e| args.kind.as_deref().is_none_or(|k| e.kind == k))
            .collect();
        let total = filtered.len();
        let listed: Vec<&&Edge> = filtered.iter().take(EDGE_LIST_CAP).collect();
        self.audit(
            &store,
            "edge_list",
            json!({ "record": args.record, "kind": args.kind, "listed": listed.len(), "total": total }),
        );
        ok(json!({
            "edges": listed,
            "listed": listed.len(),
            "total_matched": total,
            "malformed_skipped": malformed,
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
        // Inspecting authority is an operation too: audit it, so the trail
        // shows when the grant set was surveyed (X1).
        self.audit(&store, "mandate_list", json!({ "count": listed.len() }));
        ok(json!({ "mandates": listed, "now": now }))
    }
}

/// Build the human-facing approval prompt. The untrusted candidate content
/// is shown in full (never truncated: the principal must see exactly what
/// becomes authoritative) and fenced so agent-injected newlines cannot
/// impersonate manda's own framing lines. The gateway's fields come first;
/// everything after the BEGIN fence is labeled as untrusted agent input.
fn build_approval_prompt(mandate_id: &str, scope: &str, kind: &str, origin: &str, content: &str) -> String {
    format!(
        "manda: approve this commit?\n\
         mandate: {mandate_id}\n\
         scope: {scope}\n\
         kind: {kind}\n\
         origin: {origin}\n\
         The text below is proposed by the agent and is NOT verified by manda. \
         Approve only if you stand behind committing it verbatim.\n\
         ----- BEGIN CANDIDATE CONTENT (untrusted) -----\n\
         {content}\n\
         ----- END CANDIDATE CONTENT -----"
    )
}

/// Map a non-approval elicitation outcome to an audit tag and a caller
/// message. Every branch denies: consent that was not explicitly given is
/// not consent.
fn classify_elicit_outcome(
    outcome: &Result<Option<CommitApproval>, rmcp::service::ElicitationError>,
) -> (&'static str, &'static str) {
    use rmcp::service::ElicitationError as E;
    match outcome {
        Ok(Some(_)) => ("principal_declined", "the principal declined this commit"),
        Ok(None) | Err(E::NoContent) => (
            "no_approval_content",
            "the approval returned no decision; the commit was not applied",
        ),
        Err(E::UserDeclined) => ("principal_declined", "the principal declined this commit"),
        Err(E::UserCancelled) => (
            "principal_cancelled",
            "the principal dismissed the approval without deciding; the commit was not applied",
        ),
        Err(E::ParseError { .. }) => (
            "approval_parse_error",
            "the approval response could not be parsed; the commit was not applied",
        ),
        Err(E::CapabilityNotSupported) => (
            "elicitation_unavailable",
            "the client withdrew elicitation support; the commit was not applied",
        ),
        Err(E::Service(_)) => (
            "elicitation_failed",
            "the approval request failed to complete; the commit was not applied",
        ),
        // ElicitationError is #[non_exhaustive]; any future variant must
        // also deny — the default is never to commit without approval.
        Err(_) => (
            "approval_unknown_outcome",
            "the approval did not complete successfully; the commit was not applied",
        ),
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
                 write mandate, and may ask the principal to approve interactively; \
                 you cannot grant mandates from here. memory_read returns at most 3 \
                 surfaced records by design. Connections between records go through \
                 edge_append; edges you write are hypotheses, not commitments."
                    .to_string(),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rmcp::service::ElicitationError as E;

    #[test]
    fn every_non_approval_outcome_denies() {
        // A submitted form with approve=false, plus the error variants that
        // a client raises for decline / dismiss / empty — none may commit.
        for outcome in [
            Ok(Some(CommitApproval { approve: false, note: None })),
            Ok(None),
            Err(E::UserDeclined),
            Err(E::UserCancelled),
            Err(E::NoContent),
            Err(E::CapabilityNotSupported),
        ] {
            let (tag, msg) = classify_elicit_outcome(&outcome);
            assert!(!tag.is_empty());
            assert!(msg.contains("not applied") || msg.contains("declined"));
        }
    }

    #[test]
    fn approval_prompt_fences_untrusted_content_in_full() {
        // Long content must appear in full (no silent truncation) and sit
        // inside the untrusted fence, after manda's own fields.
        let content = "x".repeat(1000);
        let p = build_approval_prompt("m1", "notes", "fact", "user_approved", &content);
        assert!(p.contains(&content), "full content must be shown");
        assert!(p.contains("BEGIN CANDIDATE CONTENT (untrusted)"));
        assert!(p.contains("END CANDIDATE CONTENT"));
        // manda's framing fields precede the untrusted block.
        let fence = p.find("BEGIN CANDIDATE CONTENT").unwrap();
        assert!(p[..fence].contains("mandate: m1"));
        assert!(p[..fence].contains("scope: notes"));
    }
}
