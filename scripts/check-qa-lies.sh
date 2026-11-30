#!/usr/bin/env bash
# Checks that no release build can carry a QA-only lying feature (Bruno
# 40066): each crate's feature below must fail to compile with --release,
# with its own guard's message, so a deploy never ships a worker or backend
# that lies on purpose. Run it after changing a feature or its guard.
#
#   scripts/check-qa-lies.sh
set -euo pipefail
cd "$(dirname "$0")/.."

# crate|feature|exact compile_error! message
checks=(
  'claktory-user-apps|qa-lies|The qa-lies feature is for QA builds only: a release build never carries it.'
  'factoryd|qa-lies|The qa-lies feature is for QA builds only: a release build never carries it.'
  'factoryd|qa-person|The qa-person feature is for QA builds only: a release build never carries it.'
  'factoryd|test-hooks|The test-hooks feature is for QA builds only (the tests): a release build never carries it.'
  "claktory-qa|org-fixture|claktory-qa's org-fixture feature is for QA builds only"
)

failed=0
for check in "${checks[@]}"; do
  IFS='|' read -r crate feature guard <<<"$check"
  args=(--release --locked --color never -p "$crate" --features "$feature")
  if [[ "$crate" == claktory-qa && "$feature" == org-fixture ]]; then
    # Reach the fixture's own guard; the dependency's guard is checked above.
    args+=(--config 'profile.release.package.factoryd.debug-assertions=true')
  fi
  if output=$(cargo check "${args[@]}" 2>&1); then
    echo "FAIL: a release build of $crate with $feature compiles" >&2
    failed=1
  elif grep -Fqx "error: $guard" <<<"$output" &&
       grep -Fq "could not compile \`$crate\`" <<<"$output"; then
    echo "ok: a release build of $crate with $feature is refused"
  else
    echo "FAIL: a release build of $crate with $feature fails, but not at its guard:" >&2
    grep -E "^error" <<<"$output" | sed -n 1,10p >&2
    failed=1
  fi
done
exit "$failed"
