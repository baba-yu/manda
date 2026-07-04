# Proxy Mode — Design

Status: Design draft. Not implemented; targeted for v0.3.

## Goal

Let manda sit in front of an **existing** memory MCP server — a knowledge
graph, a vector store, an extraction pipeline — and subject it to the
[Memory I/O Contract](../spec/memory-io-contract.md) without modifying it.
The pitch stays the same: storage is replaceable, authority rules are not.

```text
agent (MCP client) ──► manda (MCP server + MCP client) ──► backend memory
                        │                                   MCP server
                        │ append/candidate lanes,           (child process)
                        │ mandate + approval on writes,
                        │ reconnection cap on reads,
                        │ audit on everything
```

## Architecture

manda spawns the backend as a child process (`TokioChildProcess` in rmcp)
and connects to it as an MCP client, while continuing to serve its own MCP
surface to the agent.

Downstream tools are **not** exposed directly. manda lists the backend's
tools at startup and maps them through an explicit classification in the
config — never through heuristics:

```toml
# manda.toml (sketch)
[backend]
command = "uvx"
args = ["some-memory-server"]

[backend.tools]
# every downstream tool MUST be classified; unclassified tools are not exposed
"search_memory"  = { class = "read" }
"add_memory"     = { class = "write", scope = "notes" }
"delete_memory"  = { class = "deny" }
```

## Gating rules

- **`read` tools** — forwarded, but the response is routed through the
  reconnection policy: at most 3 surfaced items, suppression reported,
  the call audited. The backend's ranking becomes input to the policy,
  not the final answer.
- **`write` tools** — never forwarded directly. A downstream write is
  wrapped as a candidate: the agent's call produces a candidate record
  containing the intended downstream call; `memory_commit` (mandate +
  approval) is what actually replays it against the backend. The backend
  stores only what survived the contract.
- **`deny` tools** — not exposed. Deletion is the obvious case: the
  committed lane's immutability must not be bypassable downstream.

## Provenance

Records committed through the proxy carry the backend call as provenance
(`backend_tool`, `backend_args_digest`) so the audit trail explains not
just *that* something was written, but *what mechanism* wrote it.

## Open questions

1. **Scope mapping** — one backend, one scope? Or a mapping from
   downstream collections/namespaces to manda scopes? Start with
   per-tool static scope in config (as above); revisit when a real
   backend demands more.
2. **Read amplification** — some backends return large graphs. Does the
   cap apply to items or bytes? Items first; byte budget later.
3. **Backend liveness** — if the child dies mid-session, manda should
   degrade to its own JSONL lanes rather than fail closed on reads
   (writes already fail closed by construction).

## Milestones

1. Child-process client wiring + `read` forwarding with the cap.
2. Config format + tool classification enforcement.
3. Write-as-candidate replay through `memory_commit`.
4. Conformance tests against a reference backend (the MCP
   `server-memory` example is a good first target).
