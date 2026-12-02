#!/bin/bash
set -e

INPUT=$(cat)
COMMAND=$(echo "$INPUT" | jq -r '.tool_input.command')
CWD=$(echo "$INPUT" | jq -r '.cwd')

# Only gate PR create commands
if ! echo "$COMMAND" | grep -q "gh pr create"; then
  exit 0
fi

cd "$CWD" || exit 1

# Check the tree the PR comes from: a command that starts with
# `cd <dir> &&` runs in that directory (for example a git worktree), not in
# the session's directory.
TARGET=$(printf '%s\n' "$COMMAND" | sed -n -E 's/^[[:space:]]*cd[[:space:]]+("([^"]+)"|([^[:space:];&]+))[[:space:]]*&&.*/\2\3/p' | head -1)
if [ -n "$TARGET" ]; then
  cd "$TARGET" || exit 1
fi
cd "$(git rev-parse --show-toplevel)" || exit 1

echo "Pre-PR check: building TypeScript packages..." >&2
npm run build 2>&1 >&2 || { echo "BUILD FAILED — fix build errors before creating PR" >&2; exit 2; }

echo "Pre-PR check: running biome lint..." >&2
pnpm exec biome lint shell/*/src/ apps/*/src/ 2>&1 >&2 || { echo "LINT FAILED — fix biome lint errors before creating PR" >&2; exit 2; }

echo "Pre-PR checks passed." >&2
exit 0
