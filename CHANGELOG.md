# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Fixed
- Conformidade à versão canônica (#31, regra-mãe gost#87): o `VERSION`
  volta a andar a cada merge pelo job `version-bump` pós-merge na
  esteira (regra do cccp, commit com `[skip ci]`); a CI ganha fail-fast
  de carimbo (`scripts/check-version.sh`: `VERSION` × `Cargo.toml` ×
  pacote) e a publicação passa a usar a versão integral do `VERSION`,
  sem `DELETE` versionado — versão já existente no registro falha com
  `ERR_VERSION_REPUBLISH`. O caminho `latest` segue só como alias.
  Desenho em `docs/versao-canonica.md`.

### Added
- Endereços de acesso ao levantar (#22): o servidor passa a imprimir
  uma URL por interface de rede não-loopback, com a porta efetiva do
  bind (respeitando `QUATI_BIND`), pronta para a turma usar; se só
  houver loopback, imprime um aviso claro de que apenas o acesso local
  está disponível. Antes, a única linha era `listening on
  http://0.0.0.0:3000`, que não é endereço utilizável por ninguém.
- Bootstrap de primeiro acesso (#23): com a tabela `usuarios` vazia, o
  servidor aceita o login genérico predefinido e documentado
  (`docente`/`quati`, igual em todas as instalações), criando a conta
  docente inicial com `deve_trocar_senha` forçado — a troca de senha é
  exigida na tela de login antes das demais operações. Assim que existe
  qualquer usuário real, a credencial genérica é recusada
  (fail-closed). Antes, uma instalação nova não tinha conta nenhuma,
  nenhum cadastro e nenhum caminho para entrar.
- Espelho de CI no GitHub Actions (#26): novo `.github/workflows/ci.yml`
  espelha os dois jobs canônicos da Forgejo (`check` na imagem
  `gost-ci-cross` e `build-android` na imagem `gost-ci-android`, ambas
  via GHCR) com guarda `github.server_url == 'https://github.com'`, sem
  nenhum passo de instalação e sem segredos — o registro Cargo da Gambi
  é lido de forma pública/anônima. O espelho **não publica**: o passo de
  publish do binário Android segue exclusivo do workflow canônico da
  Forgejo, que fica intocado; no lugar, o build do GitHub sobe o binário
  como artefato do run para download imediato. Merge continua sendo
  pela forja (padrão da onda 1 de CI externa).

### Fixed
- Aterrissagem pós-login (#29): `GET /` e `GET /login` passam a olhar a
  sessão — com sessão válida e senha em dia, respondem 303 para a nova
  página inicial `/inicio` (lista as sessões, com links para painel,
  projeção e editor); sem sessão ou com troca de senha pendente,
  continuam servindo a tela de login. Antes, o pós-login e o pós-troca
  de senha redirecionavam para `/`, que é a própria tela de login, e
  não havia como sair dela pela interface.
- Publicação do binário Android na CI (#20): o passo Publish passa a
  remover o arquivo versionado antes do PUT (idempotente, mesmo padrão
  já usado para o `latest`), porque o Forgejo rejeita PUT sobre arquivo
  de pacote genérico existente — quando `VERSION` não avançava entre
  pushes na main (run 10 e run 14, ambos `0.1.0-dev.12`), a publicação
  falhava com exit 22 do curl e o binário novo nunca chegava ao registro.

### Added
- Inicialização do repositório em conformidade com a norma GOST v3.
- Precache progressivo da sessão (#17): manifesto de mídia com sha-256
  (`GET /api/sessao/{id}/precache/manifesto`), download em segundo plano no
  cliente do estudante com jitter por cliente, retomada via Range e
  conferência de hash, limite de taxa por cliente no servidor ao servir
  `/acervo`, reporte de progresso com prontidão da turma no painel docente
  (`precache_progresso` via SSE) e portão de início configurável (padrão
  90%) com versão leve da questão para quem ficou para trás.
- Manifesto segmentado do precache (#19): assets acima de ~1 MiB são
  listados como segmentos lógicos de ~512 KiB (configurável via
  `QUATI_PRECACHE_SEGMENTO_BYTES` e `QUATI_PRECACHE_SEGMENTAR_ACIMA_BYTES`),
  cada um com faixa de Range e sha-256 próprio, sem duplicar mídia no
  servidor. O cliente cacheia segmento a segmento, inventaria o cache ao
  (re)entrar e retoma do primeiro segmento faltante — recarregar a página
  perde no máximo 1 segmento. Na exibição, o asset é remontado dos
  segmentos com conferência do hash completo; segmento adulterado é
  descartado e re-baixado isoladamente. Progresso e prontidão passam a
  contar segmentos (`total_unidades` no manifesto).
