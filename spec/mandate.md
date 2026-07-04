# Mandate Format

Status: Draft v0.1

A mandate is a time-boxed, scoped grant of authority from the principal.
It is the only thing that makes a write to the committed lane possible.

## Format

One JSON object per line in `mandates.jsonl`:

```json
{
  "id": "m-2026-07-notes",
  "scope": "notes/*",
  "access": ["read", "write"],
  "external_side_effects": false,
  "granted_at": "2026-07-03T00:00:00Z",
  "expires_at": "2026-08-01T00:00:00Z",
  "revoked_at": null
}
```

| Field | Required | Meaning |
|---|---|---|
| `id` | yes | Stable identifier, referenced by audit and committed records |
| `scope` | yes | Exact scope name, or prefix wildcard `name/*` |
| `access` | yes | Any of `read`, `write` |
| `external_side_effects` | no (default false) | Whether effects outside the store are permitted |
| `granted_at` | yes | When the principal granted it |
| `expires_at` | **yes** | A mandate without expiry is invalid |
| `revoked_at` | no | Set to revoke immediately |

## Matching

- `notes` covers exactly `notes`.
- `notes/*` covers `notes` and every scope under it (`notes/private`),
  but not `notes2`.

## Lifecycle

```text
grant (out-of-band, by the principal)
  → active
  → expiry passes           → lapsed   (silence means lapse)
  → revoked_at set          → revoked  (immediate)
lapsed/revoked → nothing auto-renews; continuation is a fresh grant
```

## Design rationale

- **Why out-of-band grants?** If the agent-facing interface could create
  mandates, an agent could grant itself authority and the model would be
  decorative. Granting authority must live on a channel the agent cannot
  reach — here, a file only the principal edits.
- **Why mandatory expiry?** Open-ended delegation quietly becomes
  ownership. Forced expiry converts "the agent still has access" from a
  default into a recurring, deliberate decision.
- **Why is silence lapse?** Requiring a renewal action makes the cost of
  continued delegation visible. Doing nothing is always the safe state.
