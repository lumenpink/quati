# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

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
