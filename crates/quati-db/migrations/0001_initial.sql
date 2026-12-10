CREATE TABLE node_meta (
    node_id TEXT PRIMARY KEY,
    node_name TEXT NOT NULL,
    central_url TEXT,
    pin_max_tentativas INTEGER NOT NULL DEFAULT 5,
    last_catalog_pull_at TEXT,
    last_session_push_at TEXT
);

-- Fila local de pacotes pendentes de envio ao servidor central (sessoes e trocas de senha)
CREATE TABLE sync_outbox (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    tipo_pacote TEXT NOT NULL CHECK (tipo_pacote IN ('sessao', 'credencial')),
    referencia_id TEXT NOT NULL,
    payload_json TEXT NOT NULL,
    criado_em TEXT NOT NULL,
    enviado_em TEXT,
    UNIQUE (tipo_pacote, referencia_id)
);

CREATE TABLE usuarios (
    id TEXT PRIMARY KEY,
    username TEXT NOT NULL UNIQUE,
    nome_exibicao TEXT NOT NULL,
    password_hash TEXT NOT NULL,
    deve_trocar_senha INTEGER NOT NULL DEFAULT 1,
    password_updated_at TEXT NOT NULL,
    papel TEXT NOT NULL CHECK (papel IN ('docente', 'estudante')),
    ativo INTEGER NOT NULL DEFAULT 1,
    updated_at TEXT NOT NULL,
    deleted_at TEXT
);

-- Cookies persistentes de autenticacao (evita reexecutar PBKDF2 a cada aula)
CREATE TABLE sessoes_auth (
    token_hash TEXT PRIMARY KEY,
    usuario_id TEXT NOT NULL REFERENCES usuarios(id),
    criado_em TEXT NOT NULL,
    expira_em TEXT NOT NULL,
    revogado INTEGER NOT NULL DEFAULT 0
);

-- Reset rapido de senha em sala (PIN numerico de 4 digitos)
CREATE TABLE pins_temporarios (
    usuario_id TEXT PRIMARY KEY REFERENCES usuarios(id),
    pin_hash TEXT NOT NULL,
    tentativas_restantes INTEGER NOT NULL DEFAULT 5,
    criado_em TEXT NOT NULL,
    expira_em TEXT NOT NULL,
    usado INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE turmas (
    id TEXT PRIMARY KEY,
    nome TEXT NOT NULL,
    ano_letivo INTEGER NOT NULL,
    updated_at TEXT NOT NULL,
    deleted_at TEXT
);

CREATE TABLE turma_membros (
    turma_id TEXT NOT NULL REFERENCES turmas(id),
    usuario_id TEXT NOT NULL REFERENCES usuarios(id),
    updated_at TEXT NOT NULL,
    deleted_at TEXT,
    PRIMARY KEY (turma_id, usuario_id)
);

CREATE TABLE sessoes (
    id TEXT PRIMARY KEY,
    turma_id TEXT NOT NULL REFERENCES turmas(id),
    roteiro_slug TEXT NOT NULL,
    titulo TEXT NOT NULL,
    modo_participacao TEXT NOT NULL CHECK (modo_participacao IN ('individual', 'grupo')),
    formacao_grupos TEXT NOT NULL CHECK (formacao_grupos IN ('manual', 'automatico', 'aluno')),
    max_por_grupo INTEGER NOT NULL DEFAULT 4,
    dinamica_grupo TEXT NOT NULL DEFAULT 'resposta_unica'
        CHECK (dinamica_grupo IN ('resposta_unica', 'media_equipe')),
    submissao_unica_por TEXT NOT NULL DEFAULT 'lider'
        CHECK (submissao_unica_por IN ('lider', 'primeiro_envio')),
    bonus_velocidade INTEGER NOT NULL DEFAULT 1,
    piso_percentual_tempo INTEGER NOT NULL DEFAULT 50
        CHECK (piso_percentual_tempo BETWEEN 0 AND 100),
    tempo_segundos_padrao INTEGER NOT NULL DEFAULT 45,
    embaralhar_padrao INTEGER NOT NULL DEFAULT 0,
    permitir_recuperacao_atraso INTEGER NOT NULL DEFAULT 1,
    liberar_atraso_com_gabarito_exibido INTEGER NOT NULL DEFAULT 0,
    status TEXT NOT NULL CHECK (status IN ('aguardando', 'em_andamento', 'encerrada')),
    fase TEXT NOT NULL DEFAULT 'aguardando'
        CHECK (fase IN ('aguardando', 'slide_ativo', 'questao_aberta', 'questao_encerrada', 'encerrada')),
    etapa_atual_idx INTEGER NOT NULL DEFAULT 0,
    slide_atual_idx INTEGER NOT NULL DEFAULT 0,
    questao_aberta_em TEXT,
    tempo_limite_ms INTEGER,
    iniciada_em TEXT,
    encerrada_em TEXT,
    origin_node TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

-- Registro de estudantes presentes/logados na sessao (divisor correto para media_equipe)
CREATE TABLE sessao_presenca (
    sessao_id TEXT NOT NULL REFERENCES sessoes(id),
    usuario_id TEXT NOT NULL REFERENCES usuarios(id),
    entrou_em TEXT NOT NULL,
    ultimo_visto_em TEXT NOT NULL,
    PRIMARY KEY (sessao_id, usuario_id)
);

CREATE TABLE sessao_grupos (
    id TEXT PRIMARY KEY,
    sessao_id TEXT NOT NULL REFERENCES sessoes(id),
    nome TEXT NOT NULL,
    travado INTEGER NOT NULL DEFAULT 0,
    updated_at TEXT NOT NULL
);

CREATE TABLE sessao_grupo_membros (
    grupo_id TEXT NOT NULL REFERENCES sessao_grupos(id),
    usuario_id TEXT NOT NULL REFERENCES usuarios(id),
    lider INTEGER NOT NULL DEFAULT 0,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (grupo_id, usuario_id)
);

CREATE TABLE respostas (
    id TEXT PRIMARY KEY,
    sessao_id TEXT NOT NULL REFERENCES sessoes(id),
    etapa_idx INTEGER NOT NULL,
    questao_id TEXT NOT NULL,
    usuario_id TEXT NOT NULL REFERENCES usuarios(id),
    grupo_id TEXT REFERENCES sessao_grupos(id),
    modo_submissao TEXT NOT NULL CHECK (modo_submissao IN ('individual', 'resposta_unica', 'media_equipe')),
    payload_resposta TEXT NOT NULL,
    ordem_apresentada TEXT NOT NULL,
    tardia INTEGER NOT NULL DEFAULT 0,
    correta INTEGER,
    pontos_obtidos INTEGER NOT NULL DEFAULT 0,
    tempo_resposta_ms INTEGER NOT NULL,
    respondido_em TEXT NOT NULL,
    origin_node TEXT NOT NULL,
    UNIQUE (sessao_id, etapa_idx, usuario_id)
);

-- Previne condicao de corrida quando dois integrantes enviam ao mesmo tempo em resposta_unica
CREATE UNIQUE INDEX idx_respostas_grupo_resposta_unica
    ON respostas (sessao_id, etapa_idx, grupo_id)
    WHERE modo_submissao = 'resposta_unica' AND grupo_id IS NOT NULL;
