#!/usr/bin/env bash
# Testes do scripts/check-version.sh (quati#31, gost#87 ponto 4):
# o carimbo do artefato/pacote tem de ser idêntico ao VERSION do commit.
set -u
REPO_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
SCRIPT="$REPO_ROOT/scripts/check-version.sh"
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT
PASS=0; FAIL=0

ok()   { PASS=$((PASS+1)); echo "ok - $1"; }
bad()  { FAIL=$((FAIL+1)); echo "NOT OK - $1"; }

fixture() {
  # $1 dir, $2 VERSION, $3 Cargo workspace version
  mkdir -p "$1"
  printf '%s\n' "$2" > "$1/VERSION"
  printf '[workspace.package]\nversion = "%s"\n' "$3" > "$1/Cargo.toml"
}

if [ ! -f "$SCRIPT" ]; then
  bad "scripts/check-version.sh existe"
  echo "pass=$PASS fail=$FAIL"; exit 1
fi
ok "scripts/check-version.sh existe"

V="0.1.0-dev.40+20261219.abc1234"

fixture "$TMP/igual" "$V" "$V"
if ROOT="$TMP/igual" bash "$SCRIPT" "$V" >/dev/null 2>&1; then
  ok "carimbos iguais passam"
else
  bad "carimbos iguais passam"
fi

fixture "$TMP/cargo-divergente" "$V" "0.1.0-dev.39+20261216.008be5f"
if ROOT="$TMP/cargo-divergente" bash "$SCRIPT" >/dev/null 2>&1; then
  bad "Cargo.toml divergente do VERSION falha"
else
  ok "Cargo.toml divergente do VERSION falha"
fi

fixture "$TMP/pacote-divergente" "$V" "$V"
if ROOT="$TMP/pacote-divergente" bash "$SCRIPT" "0.1.0-dev.99" >/dev/null 2>&1; then
  bad "versão do pacote divergente do VERSION falha"
else
  ok "versão do pacote divergente do VERSION falha"
fi

OUT="$(ROOT="$TMP/cargo-divergente" bash "$SCRIPT" 2>&1)"
case "$OUT" in
  *ERR_VERSION_DIVERGENCE*) ok "falha nomeia ERR_VERSION_DIVERGENCE" ;;
  *) bad "falha nomeia ERR_VERSION_DIVERGENCE (saiu: $OUT)" ;;
esac

echo "pass=$PASS fail=$FAIL"
[ "$FAIL" -eq 0 ]
