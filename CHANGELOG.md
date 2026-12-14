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
