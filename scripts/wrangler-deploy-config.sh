#!/usr/bin/env bash
# Writes <app-dir>/wrangler.deploy.toml: a copy of <app-dir>/wrangler.toml
# with account-specific values (D1 ids, R2 bucket names, Access settings)
# taken from environment variables. The committed wrangler.toml carries
# local placeholders only; `wrangler dev` and the Workers tests run on them.
# Commands that reach the Cloudflare account (`deploy`, `d1 ... --remote`)
# take `--config wrangler.deploy.toml`. The output file is git-ignored.
#
# Usage: scripts/wrangler-deploy-config.sh <app-dir> <table>:<key>=<ENV_VAR>...
#
# <table> is the TOML table that holds <key>, as written in its header
# without brackets (`vars`, `env.preview.vars`, `d1_databases`). The table
# must contain exactly one <key> line.
#
# Example:
#   BOARD_D1_DATABASE_ID=... scripts/wrangler-deploy-config.sh apps/gctrl-board \
#     d1_databases:database_id=BOARD_D1_DATABASE_ID

set -euo pipefail

if [[ $# -lt 2 ]]; then
  echo "usage: $0 <app-dir> <table>:<key>=<ENV_VAR>..." >&2
  exit 2
fi

dir="$1"
shift
src="${dir}/wrangler.toml"
out="${dir}/wrangler.deploy.toml"
tmp="$(mktemp "${dir}/.wrangler.deploy.XXXXXX")"
trap 'rm -f "${tmp}" "${tmp}.next"' EXIT
cp "${src}" "${tmp}"

for arg in "$@"; do
  target="${arg%%=*}"
  var="${arg#*=}"
  table="${target%%:*}"
  key="${target#*:}"
  if [[ "${target}" != *:* || ! "${table}" =~ ^[A-Za-z0-9_.-]+$ || ! "${key}" =~ ^[A-Za-z0-9_]+$ ]]; then
    echo "error: ${arg} is not <table>:<key>=<ENV_VAR>" >&2
    exit 2
  fi
  value="${!var:-}"
  if [[ -z "${value}" ]]; then
    echo "error: ${var} is not set" >&2
    exit 1
  fi
  # Ids, bucket names, Access team URLs and audience tags fit this set; a
  # value outside it is a mistake and must not reach the TOML file.
  if [[ ! "${value}" =~ ^[A-Za-z0-9._:/,-]+$ ]]; then
    echo "error: ${var} may contain only letters, digits and . _ : / , -" >&2
    exit 1
  fi
  if ! awk -v table="${table}" -v key="${key}" -v value="${value}" '
    /^[[:space:]]*\[/ {
      cur = $0
      sub(/^[[:space:]]*\[+[[:space:]]*/, "", cur)
      sub(/[[:space:]]*\]+[[:space:]]*(#.*)?$/, "", cur)
    }
    cur == table && $0 ~ ("^[[:space:]]*" key "[[:space:]]*=") {
      print key " = \"" value "\""
      n++
      next
    }
    { print }
    END { exit (n == 1 ? 0 : 1) }
  ' "${tmp}" > "${tmp}.next"; then
    echo "error: [${table}] in ${src} must hold exactly one ${key}" >&2
    exit 1
  fi
  mv "${tmp}.next" "${tmp}"
done

mv "${tmp}" "${out}"
trap - EXIT
echo "wrote ${out}"
