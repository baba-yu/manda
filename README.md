# Manda

> Your agent's memory has no permission model. Manda adds one.

Manda is an [MCP](https://modelcontextprotocol.io) gateway that sits between
an AI agent and its memory. It enforces a small, storage-agnostic contract:
**agents propose, principals commit, mandates authorize, and every operation
is audited.**

## The problem

Agent memory frameworks are very good at storing and retrieving context —
knowledge graphs, vector stores, extraction pipelines. But in all of them the
language model effectively holds unrestricted write authority over its own
memory: whatever it extracts from a conversation becomes a durable "fact."
What the agent said, what a document said, what you actually believe, and
what you authorized the agent to do all end up in the same undifferentiated
pile.

Manda separates them. It is not another memory store; it is the permission
layer memory stores don't have.

## How it works

```text
                        ┌─────────────────────────────┐
   agent (MCP client)   │            manda            │       storage
  ─────────────────────►│                             │
   memory_append ───────┼──► append lane    (events)  │──► events.jsonl
   memory_propose ──────┼──► candidate lane           │──► candidates.jsonl
   memory_commit ───────┼──► [origin check]           │
                        │    [mandate check] ─── ok ──┼──► committed.jsonl
   memory_read ─────────┼──► reconnection (≤3, audited)
   mandate_list ────────┼──► read-only view           │
                        │                             │
                        │   mandates.jsonl ◄──────────┼─── the principal,
                        │   (cannot be written        │    out-of-band
                        │    through this interface)  │
                        └─────────────────────────────┘
```

Three lanes, with strictly increasing authority requirements:

1. **append** — raw events. Always writable, never authoritative.
2. **candidate** — anything the agent extracts or infers. Always writable,
   never authoritative.
3. **committed** — records the principal stands behind. Requires a
   principal-side origin (`user_origin` / `user_approved` / `user_modified` /
   `user_rejected`) **and** an active write [mandate](spec/mandate.md)
   covering the record's scope.

Mandates are time-boxed, scoped grants of authority. They live in a file only
the principal edits — by design there is no MCP tool that can create one. An
interface that can grant itself authority has no authority model.

## Quick start

```sh
cargo build --release
```

Wire the binary into any MCP client, e.g. Claude Code / Claude Desktop:

```json
{
  "mcpServers": {
    "manda": {
      "command": "/path/to/manda/target/release/manda",
      "env": { "MANDA_DATA_DIR": "/home/you/.manda" }
    }
  }
}
```

Grant your first mandate (out-of-band, as intended):

```sh
echo '{"id":"m-notes","scope":"notes/*","access":["read","write"],
  "granted_at":"2026-07-03T00:00:00Z","expires_at":"2026-08-01T00:00:00Z"}' \
  >> ~/.manda/mandates.jsonl
```

When it expires, writes stop. Silence means lapse; renewal is a fresh grant.

## Tools

| Tool | Lane | Authority required |
|---|---|---|
| `memory_append` | append | none |
| `memory_propose` | candidate | none |
| `memory_commit` | committed | principal-side origin + active write mandate |
| `memory_read` | — | none (surfaces ≤ 3 records, reports the rest as suppressed) |
| `mandate_list` | — | none (read-only; can inspect authority, never grant it) |

## The contract

The rules manda enforces are specified independently of this implementation:

- [Memory I/O Contract](spec/memory-io-contract.md) — lanes, WRITE/READ
  rules, conformance checklist
- [Mandate format](spec/mandate.md) — grant, expiry, revocation, rationale
- [Edge schema](spec/edge.schema.json) — typed, append-only connections
- [Glossary](spec/glossary.md)

Anything can implement this contract; JSONL files are just the honest
default. Storage is replaceable, the authority rules are not.

## What v0 enforces vs. records

Honesty box. In v0:

- **Enforced mechanically**: mandate existence, scope coverage, expiry,
  revocation; origin whitelist; committed-lane immutability; the surfacing
  cap; the audit trail.
- **Recorded but not verified**: that a `user_approved` origin really came
  from the principal. The gateway cannot see your UI. Closing that loop
  (approval flows via MCP elicitation) is the next milestone.

## Status / roadmap

v0 is a working skeleton, not a product. Planned:

- **Proxy mode** — sit in front of an existing memory MCP server
  (mem0, Graphiti, a vector store) and subject it to the contract.
- **Approval flow** — route commits through MCP elicitation so origin
  attestation becomes verifiable.
- **Edges** — expose the typed edge lane for cross-scope connections.
- **Reconnection policy** — pluggable surface/suppress/defer logic beyond
  the naive recency filter.

Development: `cargo test && bash scripts/smoke.sh`

## License

Apache-2.0. See [LICENSE](LICENSE) and [NOTICE](NOTICE).
