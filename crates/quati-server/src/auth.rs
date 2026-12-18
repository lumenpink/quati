use crate::pbkdf2_auth::{hash_password_phc, verify_password_phc};
use crate::state::AppState;
use axum::extract::{FromRequestParts, State};
use axum::http::header::{COOKIE, SET_COOKIE};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use chrono::{Duration, Utc};
use rand::Rng;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::{Row, SqlitePool};

pub const SESSION_COOKIE_NAME: &str = "quati_session";
pub const DEFAULT_PBKDF2_ITERATIONS: u32 = 100_000;

/// Login genérico predefinido do primeiro acesso (#23), documentado no
/// README e igual em todas as instalações. Só é aceito enquanto a tabela
/// `usuarios` estiver vazia; a conta criada nasce com
/// `deve_trocar_senha = 1` e a credencial é recusada assim que existe
/// qualquer usuário real (fail-closed).
pub const BOOTSTRAP_USERNAME: &str = "docente";
pub const BOOTSTRAP_PASSWORD: &str = "quati";

/// Authenticated user extracted from persistent `quati_session` cookie.
#[derive(Debug, Clone)]
pub struct AuthUser {
    pub usuario_id: String,
    pub username: String,
    pub nome_exibicao: String,
    pub papel: String,
    pub deve_trocar_senha: bool,
}

/// Extractor enforcing `papel == "docente"`.
#[derive(Debug, Clone)]
pub struct DocenteUser(pub AuthUser);

/// Busca o usuário dono do token de sessão cru, se a sessão estiver
/// válida (não revogada, não expirada, usuário ativo).
async fn buscar_usuario_por_token(
    pool: &SqlitePool,
    token: &str,
) -> Result<Option<AuthUser>, sqlx::Error> {
    let token_hash = sha256_hex(token);
    let now = Utc::now().to_rfc3339();

    let row = sqlx::query(
        r#"
        SELECT u.id, u.username, u.nome_exibicao, u.papel, u.deve_trocar_senha
        FROM sessoes_auth s
        JOIN usuarios u ON u.id = s.usuario_id
        WHERE s.token_hash = ?
          AND s.revogado = 0
          AND s.expira_em > ?
          AND u.ativo = 1
          AND u.deleted_at IS NULL
        "#,
    )
    .bind(&token_hash)
    .bind(&now)
    .fetch_optional(pool)
    .await?;

    Ok(row.map(|r| AuthUser {
        usuario_id: r.get("id"),
        username: r.get("username"),
        nome_exibicao: r.get("nome_exibicao"),
        papel: r.get("papel"),
        deve_trocar_senha: r.get::<i64, _>("deve_trocar_senha") != 0,
    }))
}

/// Variante não-falha de `AuthUser` (#29): devolve o usuário da sessão
/// do cookie, ou `None` quando não há sessão válida. Para páginas que
/// mudam de comportamento conforme quem pede (ex.: a raiz serve o login
/// a quem não entrou e redireciona quem já entrou), sem transformar
/// "não autenticado" em erro.
pub async fn usuario_opcional(headers: &HeaderMap, state: &AppState) -> Option<AuthUser> {
    let token = extract_cookie(headers, SESSION_COOKIE_NAME)?;
    buscar_usuario_por_token(&state.pool, &token)
        .await
        .ok()
        .flatten()
}

impl FromRequestParts<AppState> for AuthUser {
    type Rejection = (StatusCode, Json<Value>);

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let token = extract_cookie(&parts.headers, SESSION_COOKIE_NAME).ok_or_else(|| {
            (
                StatusCode::UNAUTHORIZED,
                Json(json!({ "erro": "Sessão não autenticada" })),
            )
        })?;

        let user = buscar_usuario_por_token(&state.pool, &token)
            .await
            .map_err(|e| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({ "erro": e.to_string() })),
                )
            })?;

        user.ok_or_else(|| {
            (
                StatusCode::UNAUTHORIZED,
                Json(json!({ "erro": "Sessão inválida ou expirada" })),
            )
        })
    }
}

impl FromRequestParts<AppState> for DocenteUser {
    type Rejection = (StatusCode, Json<Value>);

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let user = AuthUser::from_request_parts(parts, state).await?;
        if user.papel != "docente" {
            return Err((
                StatusCode::FORBIDDEN,
                Json(json!({ "erro": "Acesso restrito à docente" })),
            ));
        }
        Ok(DocenteUser(user))
    }
}

#[derive(Debug, Deserialize)]
pub struct LoginRequest {
    pub username: String,
    pub senha: String,
}

#[derive(Debug, Deserialize)]
pub struct AlterarSenhaRequest {
    #[serde(default)]
    pub username: Option<String>,
    pub senha_atual_ou_pin: String,
    pub nova_senha: String,
}

#[derive(Debug, Deserialize)]
pub struct PinResetRequest {
    pub usuario_id: String,
}

#[derive(Debug, Serialize)]
pub struct LoginResponse {
    pub usuario_id: String,
    pub username: String,
    pub nome_exibicao: String,
    pub papel: String,
    pub deve_trocar_senha: bool,
}

/// Bootstrap do primeiro acesso (#23): se a credencial genérica foi
/// apresentada e a tabela `usuarios` está vazia, cria a conta docente
/// inicial (senha genérica, `deve_trocar_senha = 1`) e devolve seu id.
/// Com qualquer usuário existente, a credencial genérica é recusada.
async fn bootstrap_primeiro_acesso(
    state: &AppState,
    username: &str,
    senha: &str,
) -> Result<Option<String>, (StatusCode, Json<Value>)> {
    if username != BOOTSTRAP_USERNAME || senha != BOOTSTRAP_PASSWORD {
        return Ok(None);
    }

    let total: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM usuarios")
        .fetch_one(&state.pool)
        .await
        .map_err(internal_err)?;
    if total > 0 {
        return Err((
            StatusCode::UNAUTHORIZED,
            Json(json!({ "erro": "Credenciais inválidas" })),
        ));
    }

    let hash =
        hash_password_phc(BOOTSTRAP_PASSWORD, state.pbkdf2_iterations).map_err(internal_str_err)?;
    let now = Utc::now().to_rfc3339();
    let usuario_id = quati_core::new_uuid_v7();
    sqlx::query(
        r#"
        INSERT INTO usuarios (id, username, nome_exibicao, password_hash, deve_trocar_senha, password_updated_at, papel, updated_at)
        VALUES (?, ?, ?, ?, 1, ?, 'docente', ?)
        "#,
    )
    .bind(&usuario_id)
    .bind(BOOTSTRAP_USERNAME)
    .bind("Docente")
    .bind(&hash)
    .bind(&now)
    .bind(&now)
    .execute(&state.pool)
    .await
    .map_err(internal_err)?;

    Ok(Some(usuario_id))
}

/// `POST /api/auth/login`
pub async fn login_handler(
    State(state): State<AppState>,
    Json(req): Json<LoginRequest>,
) -> Result<Response, (StatusCode, Json<Value>)> {
    // #23: a credencial genérica é tratada antes do login normal — com
    // usuários no banco ela é recusada mesmo que coincida com uma senha
    // ainda não trocada da conta inicial.
    bootstrap_primeiro_acesso(&state, req.username.trim(), &req.senha).await?;

    let row = sqlx::query(
        r#"
        SELECT id, username, nome_exibicao, password_hash, deve_trocar_senha, papel
        FROM usuarios
        WHERE username = ? AND ativo = 1 AND deleted_at IS NULL
        "#,
    )
    .bind(req.username.trim())
    .fetch_optional(&state.pool)
    .await
    .map_err(internal_err)?;

    let Some(user) = row else {
        return Err((
            StatusCode::UNAUTHORIZED,
            Json(json!({ "erro": "Credenciais inválidas" })),
        ));
    };

    let stored_hash: String = user.get("password_hash");
    let valid = verify_password_phc(&req.senha, &stored_hash).unwrap_or(false);
    if !valid {
        return Err((
            StatusCode::UNAUTHORIZED,
            Json(json!({ "erro": "Credenciais inválidas" })),
        ));
    }

    let usuario_id: String = user.get("id");
    let cookie_val = create_session_cookie(&state.pool, &usuario_id).await?;

    let body = Json(LoginResponse {
        usuario_id,
        username: user.get("username"),
        nome_exibicao: user.get("nome_exibicao"),
        papel: user.get("papel"),
        deve_trocar_senha: user.get::<i64, _>("deve_trocar_senha") != 0,
    });

    let mut resp = body.into_response();
    resp.headers_mut().insert(SET_COOKIE, cookie_val);
    Ok(resp)
}

/// `POST /api/auth/pin-reset` (Exclusivo docente)
pub async fn pin_reset_handler(
    DocenteUser(_docente): DocenteUser,
    State(state): State<AppState>,
    Json(req): Json<PinResetRequest>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let exists: Option<String> = sqlx::query_scalar(
        "SELECT id FROM usuarios WHERE id = ? AND ativo = 1 AND deleted_at IS NULL",
    )
    .bind(&req.usuario_id)
    .fetch_optional(&state.pool)
    .await
    .map_err(internal_err)?;

    if exists.is_none() {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "erro": "Estudante não encontrado" })),
        ));
    }

    let max_tentativas: i64 =
        sqlx::query_scalar("SELECT pin_max_tentativas FROM node_meta LIMIT 1")
            .fetch_optional(&state.pool)
            .await
            .map_err(internal_err)?
            .unwrap_or(5);

    let pin_num: u16 = rand::thread_rng().gen_range(0..10_000);
    let pin = format!("{pin_num:04}");
    let pin_hash = hash_password_phc(&pin, 10_000).map_err(internal_str_err)?;
    let now = Utc::now();
    let expira_em = (now + Duration::minutes(15)).to_rfc3339();
    let criado_em = now.to_rfc3339();

    sqlx::query(
        r#"
        INSERT INTO pins_temporarios (usuario_id, pin_hash, tentativas_restantes, criado_em, expira_em, usado)
        VALUES (?, ?, ?, ?, ?, 0)
        ON CONFLICT(usuario_id) DO UPDATE SET
            pin_hash = excluded.pin_hash,
            tentativas_restantes = excluded.tentativas_restantes,
            criado_em = excluded.criado_em,
            expira_em = excluded.expira_em,
            usado = 0
        "#,
    )
    .bind(&req.usuario_id)
    .bind(&pin_hash)
    .bind(max_tentativas)
    .bind(&criado_em)
    .bind(&expira_em)
    .execute(&state.pool)
    .await
    .map_err(internal_err)?;

    Ok(Json(json!({
        "usuario_id": req.usuario_id,
        "pin": pin,
        "tentativas_restantes": max_tentativas,
        "expira_em": expira_em
    })))
}

/// `POST /api/auth/senha` (permite troca autenticada ou via PIN temporário de 4 dígitos)
pub async fn alterar_senha_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<AlterarSenhaRequest>,
) -> Result<Response, (StatusCode, Json<Value>)> {
    if req.nova_senha.trim().len() < 6 {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "erro": "A nova senha deve ter pelo menos 6 caracteres" })),
        ));
    }

    let target_user = resolve_target_user(&state, &headers, req.username.as_deref()).await?;
    let now_str = Utc::now().to_rfc3339();

    // Check active temporary PIN first if present
    let pin_row = sqlx::query(
        r#"
        SELECT pin_hash, tentativas_restantes, expira_em, usado
        FROM pins_temporarios
        WHERE usuario_id = ? AND usado = 0 AND expira_em > ?
        "#,
    )
    .bind(&target_user.id)
    .bind(&now_str)
    .fetch_optional(&state.pool)
    .await
    .map_err(internal_err)?;

    let mut used_pin = false;
    if let Some(pr) = pin_row {
        let restantes: i64 = pr.get("tentativas_restantes");
        if restantes > 0 {
            let pin_hash: String = pr.get("pin_hash");
            if verify_password_phc(&req.senha_atual_ou_pin, &pin_hash).unwrap_or(false) {
                used_pin = true;
                sqlx::query("UPDATE pins_temporarios SET usado = 1 WHERE usuario_id = ?")
                    .bind(&target_user.id)
                    .execute(&state.pool)
                    .await
                    .map_err(internal_err)?;
            } else if verify_password_phc(&req.senha_atual_ou_pin, &target_user.password_hash)
                .unwrap_or(false)
            {
                // Allowed: user supplied their actual current password instead of PIN
            } else {
                let next_rem = (restantes - 1).max(0);
                let mark_used = i64::from(next_rem == 0);
                sqlx::query(
                    "UPDATE pins_temporarios SET tentativas_restantes = ?, usado = ? WHERE usuario_id = ?",
                )
                .bind(next_rem)
                .bind(mark_used)
                .bind(&target_user.id)
                .execute(&state.pool)
                .await
                .map_err(internal_err)?;

                return Err((
                    StatusCode::UNAUTHORIZED,
                    Json(json!({
                        "erro": "PIN ou senha atual incorretos",
                        "tentativas_restantes": next_rem
                    })),
                ));
            }
        }
    }

    if !used_pin
        && !verify_password_phc(&req.senha_atual_ou_pin, &target_user.password_hash)
            .unwrap_or(false)
    {
        return Err((
            StatusCode::UNAUTHORIZED,
            Json(json!({ "erro": "Senha atual ou PIN inválidos" })),
        ));
    }

    let new_hash =
        hash_password_phc(&req.nova_senha, state.pbkdf2_iterations).map_err(internal_str_err)?;
    let updated_at = Utc::now().to_rfc3339();

    sqlx::query(
        r#"
        UPDATE usuarios
        SET password_hash = ?, deve_trocar_senha = 0, password_updated_at = ?, updated_at = ?
        WHERE id = ?
        "#,
    )
    .bind(&new_hash)
    .bind(&updated_at)
    .bind(&updated_at)
    .bind(&target_user.id)
    .execute(&state.pool)
    .await
    .map_err(internal_err)?;

    let outbox_payload = json!({
        "usuario_id": target_user.id,
        "password_hash": new_hash,
        "password_updated_at": updated_at
    })
    .to_string();

    sqlx::query(
        r#"
        INSERT INTO sync_outbox (tipo_pacote, referencia_id, payload_json, criado_em, enviado_em)
        VALUES ('credencial', ?, ?, ?, NULL)
        ON CONFLICT(tipo_pacote, referencia_id) DO UPDATE SET
            payload_json = excluded.payload_json,
            criado_em = excluded.criado_em,
            enviado_em = NULL
        "#,
    )
    .bind(&target_user.id)
    .bind(&outbox_payload)
    .bind(&updated_at)
    .execute(&state.pool)
    .await
    .map_err(internal_err)?;

    let cookie_val = create_session_cookie(&state.pool, &target_user.id).await?;
    let mut resp = Json(json!({
        "atualizada": true,
        "password_updated_at": updated_at
    }))
    .into_response();
    resp.headers_mut().insert(SET_COOKIE, cookie_val);
    Ok(resp)
}

struct TargetUser {
    id: String,
    password_hash: String,
}

async fn resolve_target_user(
    state: &AppState,
    headers: &HeaderMap,
    username: Option<&str>,
) -> Result<TargetUser, (StatusCode, Json<Value>)> {
    if let Some(uname) = username {
        let row = sqlx::query(
            "SELECT id, password_hash FROM usuarios WHERE username = ? AND ativo = 1 AND deleted_at IS NULL",
        )
        .bind(uname.trim())
        .fetch_optional(&state.pool)
        .await
        .map_err(internal_err)?;

        return row
            .map(|r| TargetUser {
                id: r.get("id"),
                password_hash: r.get("password_hash"),
            })
            .ok_or_else(|| {
                (
                    StatusCode::NOT_FOUND,
                    Json(json!({ "erro": "Usuário não encontrado" })),
                )
            });
    }

    let token = extract_cookie(headers, SESSION_COOKIE_NAME).ok_or_else(|| {
        (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "erro": "Informe 'username' ou autentique-se" })),
        )
    })?;
    let token_hash = sha256_hex(&token);
    let now = Utc::now().to_rfc3339();
    let row = sqlx::query(
        r#"
        SELECT u.id, u.password_hash
        FROM sessoes_auth s
        JOIN usuarios u ON u.id = s.usuario_id
        WHERE s.token_hash = ? AND s.revogado = 0 AND s.expira_em > ?
        "#,
    )
    .bind(&token_hash)
    .bind(&now)
    .fetch_optional(&state.pool)
    .await
    .map_err(internal_err)?;

    row.map(|r| TargetUser {
        id: r.get("id"),
        password_hash: r.get("password_hash"),
    })
    .ok_or_else(|| {
        (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "erro": "Sessão inválida" })),
        )
    })
}

async fn create_session_cookie(
    pool: &SqlitePool,
    usuario_id: &str,
) -> Result<HeaderValue, (StatusCode, Json<Value>)> {
    let mut raw = [0u8; 32];
    rand::thread_rng().fill(&mut raw);
    let token = hex::encode(raw);
    let token_hash = sha256_hex(&token);
    let now = Utc::now();
    let expira_em = (now + Duration::days(30)).to_rfc3339();

    sqlx::query(
        "INSERT INTO sessoes_auth (token_hash, usuario_id, criado_em, expira_em, revogado) VALUES (?, ?, ?, ?, 0)",
    )
    .bind(&token_hash)
    .bind(usuario_id)
    .bind(now.to_rfc3339())
    .bind(&expira_em)
    .execute(pool)
    .await
    .map_err(internal_err)?;

    let cookie = format!("{SESSION_COOKIE_NAME}={token}; Path=/; HttpOnly; SameSite=Lax");
    HeaderValue::from_str(&cookie).map_err(internal_str_err)
}

fn extract_cookie(headers: &HeaderMap, name: &str) -> Option<String> {
    let raw = headers.get(COOKIE)?.to_str().ok()?;
    for part in raw.split(';') {
        let trimmed = part.trim();
        if let Some((k, v)) = trimmed.split_once('=') {
            if k.trim() == name {
                return Some(v.trim().to_string());
            }
        }
    }
    None
}

pub fn sha256_hex(input: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(input.as_bytes());
    hex::encode(hasher.finalize())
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
