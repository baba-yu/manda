# Glossary

## principal

The human (or organization) whose memory this is. The sole source of
commit authority.

## agent

Any automated writer or reader: a language model, a pipeline, a resident
program. Agents propose; they do not commit.

## scope

A named region of memory (`notes`, `project/alpha`). Mandates and
records are scoped; authority never spans scopes implicitly.

## lane

One of the three write channels: append, candidate, committed. Lanes
differ in authority required, not in storage technology.

## append

Capturing a raw event so it is not lost. Appending confers no authority
and no truth.

## candidate

A record proposed by an agent — an extraction, inference, or summary —
that awaits the principal's decision. Candidates are cheap and safe
because they are inert.

## commit

The act of promoting a candidate into the committed lane. Requires a
principal-side origin and an active write mandate.

## origin

Who stands behind a commit: `user_origin` (the principal authored it),
`user_approved`, `user_modified`, or `user_rejected` (the principal
rejected it — rejection is knowledge worth keeping).

## mandate

A time-boxed, scoped grant of authority from the principal, made on a
channel agents cannot reach. See [mandate.md](mandate.md).

## reconnection

What READ does: relate committed records to the current situation and
decide what deserves attention now. Distinct from search, which returns
everything that matches.

## ReconnectionResult

The return shape of READ: surfaced records (≤ 3), suppressed count,
deferred count, and a reason.

## gateway

The enforcement point between agents and storage. manda is a gateway;
the storage behind it is replaceable.

## backend

Whatever actually stores records — JSONL files, a graph database, a
vector store. Backends implement representation; the gateway implements
authority.
