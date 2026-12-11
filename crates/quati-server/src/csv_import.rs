use crate::auth::DocenteUser;
use crate::pbkdf2_auth::hash_password_phc;
use crate::state::AppState;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::Json;
use chrono::{Datelike, Utc};
use quati_core::new_uuid_v7;
use serde::Deserialize;
use serde_json::{json, Value};

#[derive(Debug, Deserialize)]
pub struct ImportarCsvRequest {
    pub csv: String,
    #[serde(default)]
    pub ano_letivo: Option<i64>,
}

/// `POST /api/admin/turmas/importar-csv` (Exclusivo docente)
/// Formato esperado: `username;nome_exibicao;senha_inicial;turma`
pub async fn importar_csv_handler(
    DocenteUser(_docente): DocenteUser,
    State(state): State<AppState>,
    Json(req): Json<ImportarCsvRequest>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let now_dt = Utc::now();
    let now = now_dt.to_rfc3339();
    let ano = req.ano_letivo.unwrap_or_else(|| i64::from(now_dt.year()));

    let mut importados = 0usize;
    let mut turmas_criadas = 0usize;

    for (idx, line) in req.csv.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let cols: Vec<&str> = trimmed.split(';').map(str::trim).collect();
        if cols.len() < 4 {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({
                    "erro": format!("Linha {} inválida: esperado username;nome_exibicao;senha_inicial;turma", idx + 1)
                })),
            ));
        }

        // Skip CSV header row if present
        if idx == 0 && cols[0].eq_ignore_ascii_case("username") {
            continue;
        }

        let username = cols[0];
        let nome_exibicao = cols[1];
        let senha_inicial = cols[2];
        let turma_nome = cols[3];

        if username.is_empty()
            || nome_exibicao.is_empty()
            || senha_inicial.is_empty()
            || turma_nome.is_empty()
        {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({ "erro": format!("Linha {} contém campo vazio", idx + 1) })),
            ));
        }

        // 1. Find or create turma
        let turma_id = match sqlx::query_scalar::<_, String>(
            "SELECT id FROM turmas WHERE nome = ? AND ano_letivo = ? AND deleted_at IS NULL",
        )
        .bind(turma_nome)
        .bind(ano)
        .fetch_optional(&state.pool)
        .await
        .map_err(internal_err)?
        {
            Some(tid) => tid,
            None => {
                let tid = new_uuid_v7();
                sqlx::query(
                    "INSERT INTO turmas (id, nome, ano_letivo, updated_at) VALUES (?, ?, ?, ?)",
                )
                .bind(&tid)
                .bind(turma_nome)
                .bind(ano)
                .bind(&now)
                .execute(&state.pool)
                .await
                .map_err(internal_err)?;
                turmas_criadas += 1;
                tid
            }
        };

        // 2. Find or create usuario (estudante)
        let usuario_id =
            match sqlx::query_scalar::<_, String>("SELECT id FROM usuarios WHERE username = ?")
                .bind(username)
                .fetch_optional(&state.pool)
                .await
                .map_err(internal_err)?
            {
                Some(uid) => uid,
                None => {
                    let uid = new_uuid_v7();
                    let hash = hash_password_phc(senha_inicial, state.pbkdf2_iterations)
                        .map_err(internal_str_err)?;
                    sqlx::query(
                        r#"
                    INSERT INTO usuarios (
                        id, username, nome_exibicao, password_hash,
                        deve_trocar_senha, password_updated_at, papel, ativo, updated_at
                    ) VALUES (?, ?, ?, ?, 1, ?, 'estudante', 1, ?)
                    "#,
                    )
                    .bind(&uid)
                    .bind(username)
                    .bind(nome_exibicao)
                    .bind(&hash)
                    .bind(&now)
                    .bind(&now)
                    .execute(&state.pool)
                    .await
                    .map_err(internal_err)?;
                    uid
                }
            };

        // 3. Link student to turma
        sqlx::query(
            r#"
            INSERT INTO turma_membros (turma_id, usuario_id, updated_at, deleted_at)
            VALUES (?, ?, ?, NULL)
            ON CONFLICT(turma_id, usuario_id) DO UPDATE SET
                updated_at = excluded.updated_at,
                deleted_at = NULL
            "#,
        )
        .bind(&turma_id)
        .bind(&usuario_id)
        .bind(&now)
        .execute(&state.pool)
        .await
        .map_err(internal_err)?;

        importados += 1;
    }

    Ok(Json(json!({
        "ok": true,
        "importados": importados,
        "turmas_criadas": turmas_criadas
    })))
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
