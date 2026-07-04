#!/usr/bin/env bash
# End-to-end smoke test. Drives the gateway over stdio and walks the full
# lane flow: propose -> commit denied (agent origin) -> commit denied (no
# mandate) -> mandate granted out-of-band -> commit -> read.
set -u

BIN=${BIN:-target/debug/manda}
DATA=$(mktemp -d)
export MANDA_DATA_DIR=$DATA
trap 'rm -rf "$DATA"' EXIT

init='{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"smoke","version":"0"}}}'
inited='{"jsonrpc":"2.0","method":"notifications/initialized"}'

fail=0
check() {
  if grep -q "$2" <<<"$3"; then echo "ok   $1"; else echo "FAIL $1"; fail=1; fi
}

out=$(printf '%s\n' "$init" "$inited" \
  '{"jsonrpc":"2.0","id":2,"method":"tools/list"}' \
  '{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"memory_propose","arguments":{"scope":"notes","kind":"fact","content":"smoke: the principal prefers Rust"}}}' \
  '{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"memory_commit","arguments":{"candidate_id":"x","origin":"agent_origin"}}}' \
  | "$BIN" 2>/dev/null)
check "tools listed"              'memory_commit'        "$out"
check "candidate proposed"        'proposed'             "$out"
check "agent origin denied"       'no commit authority'  "$out"

cand=$(sed 's/.*"id":"\(cand-[^"]*\)".*/\1/' "$DATA/candidates.jsonl")
commit="{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/call\",\"params\":{\"name\":\"memory_commit\",\"arguments\":{\"candidate_id\":\"$cand\",\"origin\":\"user_approved\"}}}"

out=$(printf '%s\n' "$init" "$inited" "$commit" | "$BIN" 2>/dev/null)
check "commit without mandate denied" 'no active write mandate' "$out"

# The principal grants a mandate out-of-band: by editing the file. This is
# the one step that deliberately cannot happen through the MCP surface.
echo '{"id":"m-smoke","scope":"notes/*","access":["read","write"],"granted_at":"2026-07-03T00:00:00Z","expires_at":"2036-01-01T00:00:00Z"}' > "$DATA/mandates.jsonl"

out=$(printf '%s\n' "$init" "$inited" "$commit" \
  '{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"memory_read","arguments":{"scope":"notes"}}}' \
  | "$BIN" 2>/dev/null)
# NB: tool results arrive as JSON-escaped text inside the response, so
# checks must use patterns that survive escaping (no bare quotes).
check "commit under mandate"      'under_mandate'        "$out"
check "read surfaces record"      'prefers Rust'         "$out"

if [ "$fail" -ne 0 ]; then
  echo "--- last response for debugging ---"
  printf '%s\n' "$out"
fi

if [ "$fail" -eq 0 ]; then echo "smoke: all checks passed"; else echo "smoke: FAILURES"; fi
exit "$fail"
