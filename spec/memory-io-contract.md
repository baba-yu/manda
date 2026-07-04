# Memory I/O Contract

Status: Draft v0.2 (public edition)

This document fixes the contract that manda enforces. It is deliberately
independent of any storage mechanism: graph databases, vector stores, and
plain files can all sit behind a conforming gateway. The contract governs
*authority*, not representation.

## 0. The problem

Every current agent-memory system answers "how do we store and retrieve
context?" None of them answer "who is allowed to decide that something is
true?" In practice the language model holds unrestricted write authority
over its own memory: whatever it extracts from a conversation becomes a
durable fact. That conflates four things that must not be conflated:

1. what an agent said,
2. what an external source said,
3. what the principal actually believes or decided,
4. what the principal has authorized an agent to do.

This contract separates them.

## 1. Definitions

See [glossary.md](glossary.md). The two operations are redefined from the
usual CRUD meanings:

```text
WRITE = an operation that determines which semantic layer a piece of
        information is treated as — not "saving a row"
READ  = an operation that reconnects committed records to the current
        situation — not "returning search results"
```

## 2. Lanes

A conforming gateway maintains three write lanes with strictly increasing
authority requirements:

```text
append lane      raw events (messages, tool results, observations)
                 → always writable, never authoritative

candidate lane   records an agent proposes (extractions, inferences)
                 → always writable, never authoritative

committed lane   records the principal has committed
                 → writable only with principal-side origin
                   AND an active write mandate
```

## 3. WRITE rules

- **W1 — WRITE is commit, not save.** Adding a record to storage and
  making it authoritative are separate acts.
- **W2 — Append is not commit.** Raw event capture never produces
  authoritative records, regardless of volume.
- **W3 — Agent writes default to candidate.** Anything a model extracts,
  infers, or summarizes enters the candidate lane.
- **W4 — Agents hold no commit authority.** A commit requires an origin in
  `{user_origin, user_approved, user_modified, user_rejected}`. The
  agent's own output is not an admissible origin. Note that rejection is
  committable: "the principal rejected X" is knowledge.
- **W5 — Commits require an active write mandate** covering the record's
  scope (see [mandate.md](mandate.md)).
- **W6 — Committed records are immutable.** Corrections are made by
  committing a superseding record, never by editing or deleting.
- **W7 — Agent output never becomes principal understanding by decay.**
  No pipeline may promote candidates to committed on age, frequency,
  confidence score, or any other agent-side signal.

## 4. READ rules

- **R1 — READ is reconnection, not search.** The return value is a
  judgment about what should surface now, not a ranked dump.
- **R2 — READ returns a ReconnectionResult**: surfaced records, a
  suppressed count, a deferred count, and a reason.
- **R3 — Surfaced records are capped at 3.** Suppression is reported, not
  silent: the caller always learns how much was withheld.
- **R4 — Suppress and defer are first-class outcomes.** Returning nothing,
  with a reason, is a valid and often correct response.

## 5. Authority rules

- **A1 — Mandates are the only source of write authority.**
- **A2 — Mandates are granted out-of-band.** A conforming gateway MUST NOT
  expose mandate creation, extension, or renewal through the same
  interface agents use. An interface that can grant itself authority has
  no authority model.
- **A3 — Expiry is mandatory.** A mandate without an expiry is invalid.
  Silence at expiry means lapse; continuation requires a fresh grant.
- **A4 — Revocation is immediate and unconditional.**

## 6. Audit

- **X1 — Every operation through the gateway is auditable.** The audit
  trail is readable by the principal at any time and is itself
  append-only.

## 7. Conformance

A conforming gateway MUST:

- refuse commits whose origin is not principal-side (W4)
- refuse commits without an active covering write mandate (W5)
- keep the committed lane append-only (W6)
- cap surfaced records at 3 and report suppression (R3)
- refuse to grant, extend, or renew mandates through the agent-facing
  interface (A2)
- reject mandates without expiry (A3)
- write an audit record for every operation (X1)

A conforming gateway SHOULD:

- preserve provenance on candidates and carry it into committed records
- treat malformed mandate records as absent rather than permissive
- verify principal-side origins interactively where the client protocol
  allows (e.g. MCP elicitation), record whether verification happened,
  and re-validate authority after any approval wait

## 8. What this contract does not cover

Storage layout, retrieval quality, embedding models, graph schemas, and
summarization strategy are all implementation concerns of the backend.
The reference implementation ships plain JSONL files; anything can
replace them as long as the rules above hold.
