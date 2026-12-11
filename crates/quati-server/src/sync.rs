use crate::state::AppState;
use axum::body::Body;
use axum::extract::{FromRequestParts, Path, Query, State};
use axum::http::header::{AUTHORIZATION, CONTENT_TYPE};
use axum::http::request::Parts;
use axum::http::StatusCode;
use axum::response::{Json, Response};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::{Row, SqlitePool};
use std::collections::HashMap;
use std::path::{Component, Path as StdPath};

/// Extractor enforcing `Authorization: Bearer <node_token>` for `/api/sync/*`.
pub struct SyncNodeAuth;

impl FromRequestParts<AppState> for SyncNodeAuth {
    type Rejection = (StatusCode, Json<Value>);

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let auth_hdr = parts
            .headers
            .get(AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        let token = auth_hdr.strip_prefix("Bearer ").unwrap_or("").trim();

        if token.is_empty() || token != state.sync_token {
            return Err((
                StatusCode::UNAUTHORIZED,
                Json(json!({ "erro": "Token de sincronia inválido ou ausente" })),
            ));
        }
        Ok(Self)
    }
}

#[derive(Debug, Deserialize)]
pub struct CatalogoQuery {
    #[serde(default)]
    pub since: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArquivoManifesto {
    pub path: String,
    pub sha256: String,
}

#[derive(Debug, Deserialize)]
pub struct AssetsDiffRequest {
    pub arquivos: Vec<ArquivoManifesto>,
}

#[derive(Debug, Deserialize)]
pub struct AtualizacaoSenha {
    pub usuario_id: String,
    pub password_hash: String,
    pub password_updated_at: String,
}

#[derive(Debug, Deserialize)]
pub struct SessaoPushPayload {
    pub sessao: Value,
    #[serde(default)]
    pub presencas: Vec<Value>,
    #[serde(default)]
    pub grupos: Vec<Value>,
    #[serde(default)]
    pub respostas: Vec<Value>,
}

#[derive(Debug, Deserialize)]
pub struct SyncSessoesRequest {
    pub origin_node: String,
    #[serde(default)]
    pub atualizacoes_senha: Vec<AtualizacaoSenha>,
    #[serde(default)]
    pub sessoes: Vec<SessaoPushPayload>,
}

/// `GET /api/sync/catalogo?since=<timestamp>`
pub async fn sync_catalogo_handler(
    _auth: SyncNodeAuth,
    Query(q): Query<CatalogoQuery>,
    State(state): State<AppState>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let since = q.since.as_deref().unwrap_or("");

    let usuarios = sqlx::query(
        "SELECT id, username, nome_exibicao, password_hash, deve_trocar_senha, password_updated_at, papel, ativo, updated_at, deleted_at FROM usuarios WHERE updated_at >= ?",
    )
    .bind(since)
    .fetch_all(&state.pool)
    .await
    .map_err(internal_err)?;

    let turmas = sqlx::query(
        "SELECT id, nome, ano_letivo, updated_at, deleted_at FROM turmas WHERE updated_at >= ?",
    )
    .bind(since)
    .fetch_all(&state.pool)
    .await
    .map_err(internal_err)?;

    let membros = sqlx::query(
        "SELECT turma_id, usuario_id, updated_at, deleted_at FROM turma_membros WHERE updated_at >= ?",
    )
    .bind(since)
    .fetch_all(&state.pool)
    .await
    .map_err(internal_err)?;

    let acervo = scan_acervo_hashes(&state.acervo_dir).map_err(internal_str_err)?;

    Ok(Json(json!({
        "usuarios": usuarios.into_iter().map(|r| json!({
            "id": r.get::<String, _>("id"),
            "username": r.get::<String, _>("username"),
            "nome_exibicao": r.get::<String, _>("nome_exibicao"),
            "password_hash": r.get::<String, _>("password_hash"),
            "deve_trocar_senha": r.get::<i64, _>("deve_trocar_senha") != 0,
            "password_updated_at": r.get::<String, _>("password_updated_at"),
            "papel": r.get::<String, _>("papel"),
            "ativo": r.get::<i64, _>("ativo") != 0,
            "updated_at": r.get::<String, _>("updated_at"),
            "deleted_at": r.get::<Option<String>, _>("deleted_at"),
        })).collect::<Vec<_>>(),
        "turmas": turmas.into_iter().map(|r| json!({
            "id": r.get::<String, _>("id"),
            "nome": r.get::<String, _>("nome"),
            "ano_letivo": r.get::<i64, _>("ano_letivo"),
            "updated_at": r.get::<String, _>("updated_at"),
            "deleted_at": r.get::<Option<String>, _>("deleted_at"),
        })).collect::<Vec<_>>(),
        "turma_membros": membros.into_iter().map(|r| json!({
            "turma_id": r.get::<String, _>("turma_id"),
            "usuario_id": r.get::<String, _>("usuario_id"),
            "updated_at": r.get::<String, _>("updated_at"),
            "deleted_at": r.get::<Option<String>, _>("deleted_at"),
        })).collect::<Vec<_>>(),
        "acervo": acervo
    })))
}

/// `POST /api/sync/assets/diff`
pub async fn sync_assets_diff_handler(
    _auth: SyncNodeAuth,
    State(state): State<AppState>,
    Json(req): Json<AssetsDiffRequest>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let central = scan_acervo_hashes(&state.acervo_dir).map_err(internal_str_err)?;
    let local_map: HashMap<&str, &str> = req
        .arquivos
        .iter()
        .map(|a| (a.path.as_str(), a.sha256.as_str()))
        .collect();

    let mut faltando = Vec::new();
    for item in &central {
        match local_map.get(item.path.as_str()) {
            Some(&h) if h == item.sha256 => {}
            _ => faltando.push(item.path.clone()),
        }
    }

    Ok(Json(json!({ "faltando": faltando })))
}

/// `GET /api/sync/acervo/{*path}` — Per-file download from `acervo/` (no path traversal).
pub async fn sync_acervo_file_handler(
    _auth: SyncNodeAuth,
    Path(rel_path): Path<String>,
    State(state): State<AppState>,
) -> Result<Response, (StatusCode, Json<Value>)> {
    let rel = StdPath::new(&rel_path);
    if rel.is_absolute()
        || rel.components().any(|c| {
            matches!(
                c,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            )
        })
    {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "erro": "Caminho inválido" })),
        ));
    }

    let full = state.acervo_dir.join(rel);
    let bytes = tokio::fs::read(&full).await.map_err(|_| {
        (
            StatusCode::NOT_FOUND,
            Json(json!({ "erro": "Arquivo não encontrado no acervo" })),
        )
    })?;

    let resp = Response::builder()
        .status(StatusCode::OK)
        .header(CONTENT_TYPE, "application/octet-stream")
        .body(Body::from(bytes))
        .map_err(internal_str_err)?;
    Ok(resp)
}

/// `POST /api/sync/sessoes` — Reconciles offline password updates by timestamp and stores append-only sessions.
pub async fn sync_sessoes_handler(
    _auth: SyncNodeAuth,
    State(state): State<AppState>,
    Json(req): Json<SyncSessoesRequest>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let mut senhas_aplicadas = 0usize;
    let mut sessoes_recebidas = 0usize;
    let now = Utc::now().to_rfc3339();

    for upd in &req.atualizacoes_senha {
        let res = sqlx::query(
            r#"
            UPDATE usuarios
            SET password_hash = ?, deve_trocar_senha = 0, password_updated_at = ?, updated_at = ?
            WHERE id = ? AND password_updated_at < ?
            "#,
        )
        .bind(&upd.password_hash)
        .bind(&upd.password_updated_at)
        .bind(&now)
        .bind(&upd.usuario_id)
        .bind(&upd.password_updated_at)
        .execute(&state.pool)
        .await
        .map_err(internal_err)?;

        if res.rows_affected() > 0 {
            senhas_aplicadas += 1;
        }
    }

    for item in &req.sessoes {
        let Some(sid) = item.sessao.get("id").and_then(Value::as_str) else {
            continue;
        };
        let payload_str = serde_json::to_string(&item.sessao).map_err(internal_str_err)?;
        let out_res = sqlx::query(
            r#"
            INSERT INTO sync_outbox (tipo_pacote, referencia_id, payload_json, criado_em, enviado_em)
            VALUES ('sessao', ?, ?, ?, ?)
            ON CONFLICT(tipo_pacote, referencia_id) DO NOTHING
            "#,
        )
        .bind(sid)
        .bind(&payload_str)
        .bind(&now)
        .bind(&now)
        .execute(&state.pool)
        .await
        .map_err(internal_err)?;

        if out_res.rows_affected() > 0 {
            sessoes_recebidas += 1;
        }
    }

    Ok(Json(json!({
        "ok": true,
        "origin_node": req.origin_node,
        "senhas_aplicadas": senhas_aplicadas,
        "sessoes_recebidas": sessoes_recebidas
    })))
}

/// Queues a finished session bundle in `sync_outbox` for future upstream push.
pub async fn enfileirar_sessao_outbox(
    pool: &SqlitePool,
    sessao_id: &str,
) -> Result<(), sqlx::Error> {
    let now = Utc::now().to_rfc3339();
    let payload = json!({ "sessao_id": sessao_id, "encerrada_em": now }).to_string();
    sqlx::query(
        r#"
        INSERT INTO sync_outbox (tipo_pacote, referencia_id, payload_json, criado_em, enviado_em)
        VALUES ('sessao', ?, ?, ?, NULL)
        ON CONFLICT(tipo_pacote, referencia_id) DO UPDATE SET
            payload_json = excluded.payload_json,
            criado_em = excluded.criado_em,
            enviado_em = NULL
        "#,
    )
    .bind(sessao_id)
    .bind(&payload)
    .bind(&now)
    .execute(pool)
    .await?;
    Ok(())
}

fn scan_acervo_hashes(root: &StdPath) -> Result<Vec<ArquivoManifesto>, std::io::Error> {
    let mut out = Vec::new();
    if !root.exists() {
        return Ok(out);
    }
    collect_dir_hashes(root, root, &mut out)?;
    out.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(out)
}

fn collect_dir_hashes(
    base: &StdPath,
    dir: &StdPath,
    out: &mut Vec<ArquivoManifesto>,
) -> Result<(), std::io::Error> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if path.is_dir() {
            collect_dir_hashes(base, &path, out)?;
        } else if path.is_file() {
            let bytes = std::fs::read(&path)?;
            let mut hasher = Sha256::new();
            hasher.update(&bytes);
            let sha256 = hex::encode(hasher.finalize());
            let rel = path
                .strip_prefix(base)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            out.push(ArquivoManifesto { path: rel, sha256 });
        }
    }
    Ok(())
}

fn internal_err(e: sqlx::Error) -> (StatusCode, Json<Value>) {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({ "erro": e.to_string() })),
    )
}

fn internal_str_err(e: impl ToString) -> (StatusCode, Json<Value>) {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({ "erro": e.to_string() })),
    )
}
