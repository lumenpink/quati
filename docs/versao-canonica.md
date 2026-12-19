# Versão canônica do artefato (gost#87, quati#31)

Mecanismo em produção desde 2026-12-19 (PR #32, merge `e55e4db`).

Regra-mãe: lumen/gost#87 — todo artefato distribuído carrega exatamente a
versão canônica do commit de onde foi construído, a que o cccp calcula e
que está no `VERSION` da main naquele commit. Versão é identidade, não
rótulo: é proibido republicar conteúdo diferente sob a mesma versão.

## O problema que este desenho resolve

O bump de versão morava no merge local do cccp. Quando o merge passou a
ser só pela forja, o bump ficou órfão: o `VERSION` congelou em
`0.1.0-dev.39+20261216.008be5f` (2026-12-16) e a CI republicou conteúdo
novo sob a mesma versão dev.39 em 2026-12-18 (conserto do quati#29),
apagando o pacote anterior com `DELETE` antes do `PUT`.

## Mecanismo adotado (desenho do lauda#233, adaptado)

Tudo vive em `.forgejo/workflows/ci.yml`, sem instalar nada em runtime
(CI hermética). Se o `cccp` faltar na imagem `gost-ci`, o job falha com
`ERR_CCCP_AUSENTE` — a correção é na imagem, nunca no workflow.

1. **Job `version-bump`** (só em `push` na `main`, depois do job `check`):
   - Guarda anti-laço: se o commit do HEAD já é um commit de bump
     (`chore(version): bump …` / `[skip ci]`), sai sem fazer nada.
   - Calcula a versão canônica do commit com `cccp gen-version -f dev`.
   - Se ela difere do `VERSION`, grava com `cccp gen-version -f dev -w`
     (o cccp atualiza o `VERSION` e sincroniza os `Cargo.toml`) e commita
     de volta na `main`: `chore(version): bump para <versão> (ref #31)
     [skip ci]`, com retry de `pull --rebase` em caso de corrida.
   - O `[skip ci]` impede que o commit de bump redispar a esteira; a
     publicação da nova versão acontece no próximo ciclo da `main`,
     quando ela já é o `VERSION` do commit gerador.
2. **Fail-fast na borda** (`scripts/check-version.sh`, roda no job
   `build-android` em todo evento, inclusive PR):
   - Compara o `VERSION` do commit com a versão do workspace em
     `Cargo.toml` (o carimbo embutido no binário via `CARGO_PKG_VERSION`)
     e com a versão do pacote a publicar; divergência é
     `ERR_VERSION_DIVERGENCE` e o job falha.
   - Na publicação (`push`, fora de PR), consulta o registro genérico da
     Gambi: se a versão já existe, falha com `ERR_VERSION_REPUBLISH` —
     republicar sob a mesma versão é proibido (ponto 3 da regra). Os
     `DELETE` prévios ao `PUT` foram removidos do passo de publicação.
3. **Publicação**: o pacote `quati-server` é publicado com a versão
   integral do `VERSION` (inclui os metadados `+data.hash`, como nos
   demais pacotes genéricos da Gambi). O caminho `latest` segue sendo
   publicado como alias de conveniência — nunca como identidade.

## Ciclo esperado a cada merge na main

```text
merge M ──► run da main: check ✓ · version-bump grava gen(M) no VERSION
            e commita B [skip ci] · build-android publica VERSION(M)
            (versão do ciclo anterior, ainda inédita no registro)
próximo merge ──► publica a versão gravada em B, e assim por diante
```

Cada versão é publicada exatamente uma vez; o `VERSION` anda a cada
merge; pacote, `Cargo.toml` e `VERSION` dizem sempre o mesmo número.

## Provas exigidas (aceite do quati#31)

- Próximo pacote no registro com versão idêntica ao `VERSION` do commit
  gerador (listagem em `/api/v1/packages/lumen?type=generic`).
- Vermelho provado: carimbo divergente (ex.: `Cargo.toml` dessincronizado
  do `VERSION`) falha no `check-version.sh` — suíte
  `tests/test-version-check.sh` e run de teste.
- `VERSION` da main andando com os merges (commit de bump visível).

Registro da fase 7 do #31: `cargo mutants --in-diff` sobre o diff do
ciclo retornou "No mutants to filter" — o ciclo não toca código de
produção Rust (só workflow, script shell, testes e documentação), logo
não há mutantes a matar; os mutantes do carimbo (versões divergentes)
são mortos pelas fixtures de `tests/test-version-check.sh`.
