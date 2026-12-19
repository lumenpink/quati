#!/usr/bin/env bash
# Auditoria do workflow .forgejo/workflows/ci.yml (quati#31, gost#87):
# bump pós-merge na esteira, fail-fast de carimbo, sem republicação,
# latest só como alias. Nenhuma instalação em runtime (CI hermética).
set -u
REPO_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
WF="$REPO_ROOT/.forgejo/workflows/ci.yml"
PASS=0; FAIL=0
ok()  { PASS=$((PASS+1)); echo "ok - $1"; }
bad() { FAIL=$((FAIL+1)); echo "NOT OK - $1"; }
has() { grep -qF "$2" "$WF" && ok "$1" || bad "$1"; }
hasnt() { grep -qF "$2" "$WF" && bad "$1" || ok "$1"; }

has "job version-bump existe" "version-bump:"
has "bump usa a regra do cccp (gen-version)" "cccp gen-version -f dev"
has "bump grava com gen-version -w" "gen-version -f dev -w"
has "commit de bump carrega [skip ci]" "[skip ci]"
has "bump só em push na main" "github.ref == 'refs/heads/main'"
has "check de carimbo roda na esteira" "scripts/check-version.sh"
has "republicação falha (ERR_VERSION_REPUBLISH)" "ERR_VERSION_REPUBLISH"
has "latest segue como alias" "quati-server/latest/"
has "publicação só em push (main)" "github.event_name == 'push'"
if grep "X DELETE" "$WF" | grep -qF '${VERSION}'; then
  bad "nenhum DELETE sobre a versão versionada"
else
  ok "nenhum DELETE sobre a versão versionada"
fi
hasnt "nenhuma instalação em runtime (apt)" "apt-get install"
hasnt "nenhuma instalação em runtime (curl|sh)" "curl -fsSL https://"

echo "pass=$PASS fail=$FAIL"
[ "$FAIL" -eq 0 ]
