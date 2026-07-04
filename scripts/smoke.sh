#!/usr/bin/env bash
# End-to-end smoke test. Drives the gateway over stdio and walks the full
# lane flow: propose -> commit denied (agent origin) -> commit denied (no
# mandate) -> mandate granted out-of-band -> commit -> read -> edges.
#
# NB1: tool results arrive as JSON-escaped text inside the response, so
# checks must use patterns that survive escaping (no bare quotes).
# NB2: the server handles requests CONCURRENTLY — within one session there
# is no ordering guarantee between tool calls. Every step that depends on
# a previous write runs as its own server invocation.
set -u

BIN=${BIN:-target/debug/manda}
DATA=$(mktemp -d)
export MANDA_DATA_DIR=$DATA
trap 'rm -rf "$DATA"' EXIT

init='{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"smoke","version":"0"}}}'
inited='{"jsonrpc":"2.0","method":"notifications/initialized"}'

fail=0
check() {
  if grep -q "$2" <<<"$3"; then echo "ok   $1"; else echo "FAIL $1"; fail=1; last_fail_out=$3; fi
}
run() {
  printf '%s\n' "$init" "$inited" "$@" | "$BIN" 2>/dev/null
}

out=$(run \
  '{"jsonrpc":"2.0","id":2,"method":"tools/list"}' \
  '{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"memory_propose","arguments":{"scope":"notes","kind":"fact","content":"smoke: the principal prefers Rust"}}}' \
  '{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"memory_commit","arguments":{"candidate_id":"x","origin":"agent_origin"}}}')
check "tools listed"              'memory_commit'        "$out"
check "candidate proposed"        'proposed'             "$out"
check "agent origin denied"       'no commit authority'  "$out"

cand=$(sed 's/.*"id":"\(cand-[^"]*\)".*/\1/' "$DATA/candidates.jsonl")
commit="{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/call\",\"params\":{\"name\":\"memory_commit\",\"arguments\":{\"candidate_id\":\"$cand\",\"origin\":\"user_approved\"}}}"

out=$(run "$commit")
check "commit without mandate denied" 'no active write mandate' "$out"

# The principal grants a mandate out-of-band: by editing the file. This is
# the one step that deliberately cannot happen through the MCP surface.
# A leading malformed line verifies read_lane skips it instead of poisoning
# the whole mandate set.
printf '%s\n%s\n' \
  'this line is not json — a hand-edit typo' \
  '{"id":"m-smoke","scope":"notes/*","access":["read","write"],"granted_at":"2026-07-03T00:00:00Z","expires_at":"2036-01-01T00:00:00Z"}' \
  > "$DATA/mandates.jsonl"

out=$(run "$commit")
check "malformed mandate line skipped"  'under_mandate'   "$out"
check "commit under mandate"      'under_mandate'        "$out"

# This client declares no elicitation capability, so with the default
# approval mode the commit must be recorded as an unverified attestation.
check "attestation flagged unverified" '"origin_verified":false' "$(cat "$DATA/committed.jsonl")"

out=$(run '{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"memory_read","arguments":{"scope":"notes"}}}')
check "read surfaces record"      'prefers Rust'         "$out"

out=$(run '{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"edge_append","arguments":{"from":"com-a","to":"com-b","kind":"informed_by","to_label":"target b"}}}')
check "edge appended as agent"    'edge-'                "$out"
check "edge author is agent"      '"author":"agent"'     "$(cat "$DATA/edges.jsonl")"

out=$(run '{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"edge_list","arguments":{"record":"com-a"}}}')
check "edge listed by record"     'informed_by'          "$out"

out=$(run '{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"edge_list","arguments":{"record":"com-nonexistent"}}}')
check "edge filter excludes"      'total_matched..: 0'   "$out"

# mandate_list must be audited (X1) — inspecting authority is an operation.
run '{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"mandate_list","arguments":{}}}' >/dev/null
check "mandate_list is audited"   'mandate_list'         "$(cat "$DATA/audit.jsonl")"

# A denied commit for a bogus candidate must leave an audit trail. Origin is
# principal-side so it passes the origin gate and reaches the candidate check.
run "{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/call\",\"params\":{\"name\":\"memory_commit\",\"arguments\":{\"candidate_id\":\"cand-does-not-exist\",\"origin\":\"user_origin\"}}}" >/dev/null
check "denied commit is audited"  'no_such_candidate'    "$(cat "$DATA/audit.jsonl")"

if [ "$fail" -ne 0 ]; then
  echo "--- last failing response for debugging ---"
  printf '%s\n' "${last_fail_out:-}"
  echo "smoke: FAILURES"
else
  echo "smoke: all checks passed"
fi
exit "$fail"
