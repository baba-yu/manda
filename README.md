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

Grant your first mandate (out-of-band, as intended). Each mandate is **one
JSON object on one line** — keep it on a single line:

```sh
echo '{"id":"m-notes","scope":"notes/*","access":["read","write"],"granted_at":"2026-07-03T00:00:00Z","expires_at":"2026-08-01T00:00:00Z"}' >> ~/.manda/mandates.jsonl
```

When it expires, writes stop. Silence means lapse; renewal is a fresh grant.

> **One writer per data dir.** manda serializes writes within a process, but
> does not take cross-process file locks. Point each MCP client at its own
> `MANDA_DATA_DIR`; two manda processes sharing one directory can race.
> Cross-process locking is on the roadmap.

## Tools

| Tool | Lane | Authority required |
|---|---|---|
| `memory_append` | append | none |
| `memory_propose` | candidate | none |
| `memory_commit` | committed | principal-side origin + active write mandate + interactive approval where supported |
| `memory_read` | — | none (surfaces ≤ 3 records, reports the rest as suppressed) |
| `edge_append` | edges | none (always recorded as `author: "agent"` — a hypothesis, not a commitment) |
| `edge_list` | — | none (read-only) |
| `mandate_list` | — | none (read-only; can inspect authority, never grant it) |

## Approval modes

When the MCP client supports [elicitation](https://modelcontextprotocol.io),
`memory_commit` asks the principal to approve interactively before writing,
and the committed record carries `origin_verified: true`. Set `MANDA_APPROVAL`
to choose the behavior:

| Mode | With elicitation | Without elicitation |
|---|---|---|
| `elicit` (default) | ask the principal; anything but an explicit approval — decline, dismiss, empty, or a failed request — denies | fall back to attestation, flagged `origin_verified: false` |
| `strict` | ask the principal; anything but an explicit approval denies | deny all commits |
| `attest` | never ask | record attestations only (v0.1 behavior) |

On a client that supports elicitation, manda never downgrades to an
attestation: if it asked and did not get an explicit approval, the commit is
denied. Attestations happen only where there is no interactive channel at all.

The store lock is released while approval is pending, and the commit is
re-validated afterwards — a mandate that lapsed or a candidate committed
concurrently while the principal was deciding is caught before the write.

## The contract

The rules manda enforces are specified independently of this implementation:

- [Memory I/O Contract](spec/memory-io-contract.md) — lanes, WRITE/READ
  rules, conformance checklist
- [Mandate format](spec/mandate.md) — grant, expiry, revocation, rationale
- [Edge schema](spec/edge.schema.json) — typed, append-only connections
- [Glossary](spec/glossary.md)

Anything can implement this contract; JSONL files are just the honest
default. Storage is replaceable, the authority rules are not.

## What is enforced vs. recorded

Honesty box. As of v0.2:

- **Enforced mechanically**: mandate existence, scope coverage, expiry,
  revocation; origin whitelist; committed-lane immutability; the surfacing
  cap; interactive approval on clients that support elicitation (including
  re-validation after the approval wait); the full candidate content shown
  in the approval prompt, fenced so it cannot spoof manda's framing. Every
  operation writes an audit record, and a commit is refused if its audit
  record cannot be written.
- **Recorded but not verified**: on clients *without* elicitation support,
  origin remains an attestation — permanently flagged
  `origin_verified: false` in the record. Use `MANDA_APPROVAL=strict` to
  refuse such commits entirely.
- **Best-effort under I/O failure**: audit records on *read* paths are
  best-effort (a read still returns if its audit line cannot be written);
  only the commit path fails closed on audit-write failure.
- **Single-writer**: no cross-process file locking yet — one
  `MANDA_DATA_DIR` per client (see Quick start).

## Status / roadmap

- ~~**Approval flow**~~ — done (v0.2): commits route through MCP
  elicitation where supported; see [Approval modes](#approval-modes).
- ~~**Edges**~~ — done (v0.2): typed, append-only edge lane per
  [edge.schema.json](spec/edge.schema.json); agent edges are hypotheses.
- **Reconnection policy** — the surface/suppress/defer logic is behind a
  trait (v0.2); only the recency policy ships so far. Richer policies
  (decay, deferral windows) planned.
- **Cross-process locking** — advisory file locks so several clients can
  safely share one data dir.
- **Proxy mode** — sit in front of an existing memory MCP server and
  subject it to the contract. Design: [docs/proxy-mode.md](docs/proxy-mode.md).

Development: `cargo build && cargo test && bash scripts/smoke.sh`
(the smoke test runs the debug binary, so build it first).

## License

Apache-2.0. See [LICENSE](LICENSE) and [NOTICE](NOTICE).
