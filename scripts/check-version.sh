#!/usr/bin/env bash
# check-version.sh — fail-fast de carimbo da versão canônica (gost#87, quati#31).
#
# Compara o VERSION do commit com:
#   1. a versão do workspace em Cargo.toml ([workspace.package]) — o
#      carimbo embutido no binário via CARGO_PKG_VERSION;
#   2. a versão do pacote a publicar, quando passada como argumento.
# Divergência é erro ruidoso (ERR_VERSION_DIVERGENCE), nunca aviso.
#
# Uso: scripts/check-version.sh [VERSAO_DO_PACOTE]
# ROOT pode ser sobrescrito para testes com fixtures.
set -u
ROOT="${ROOT:-$(cd "$(dirname "$0")/.." && pwd)}"

fail() {
  echo "ERR_VERSION_DIVERGENCE: $1" >&2
  exit 1
}

[ -f "$ROOT/VERSION" ] || fail "VERSION não encontrado em $ROOT"
VERSION="$(tr -d '[:space:]' < "$ROOT/VERSION")"
[ -n "$VERSION" ] || fail "VERSION vazio em $ROOT"

[ -f "$ROOT/Cargo.toml" ] || fail "Cargo.toml não encontrado em $ROOT"
CARGO_VERSION="$(awk '
  /^\[workspace\.package\]/ { dentro = 1; next }
  /^\[/ { dentro = 0 }
  dentro && /^version[[:space:]]*=/ {
    linha = $0
    sub(/^[^"]*"/, "", linha)
    sub(/".*$/, "", linha)
    print linha
    exit
  }
' "$ROOT/Cargo.toml")"
[ -n "$CARGO_VERSION" ] || fail "versão do workspace não encontrada em $ROOT/Cargo.toml"

[ "$CARGO_VERSION" = "$VERSION" ] || \
  fail "Cargo.toml (workspace) = $CARGO_VERSION difere de VERSION = $VERSION"

if [ "${1:-}" != "" ] && [ "$1" != "$VERSION" ]; then
  fail "versão do pacote a publicar = $1 difere de VERSION = $VERSION"
fi

echo "✓ carimbo canônico confere: $VERSION"
