use crate::auth::{AuthUser, DocenteUser};
use crate::state::AppState;
use askama::Template;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Json, Response};
use serde_json::{json, Value};
use sqlx::Row;

#[derive(Template)]
#[template(path = "login.html")]
struct LoginTemplate;

#[derive(Template)]
#[template(path = "sala_estudante.html")]
struct SalaEstudanteTemplate {
    sessao_id: String,
    titulo: String,
    estudante_nome: String,
}

#[derive(Template)]
#[template(path = "painel_docente.html")]
struct PainelDocenteTemplate {
    sessao_id: String,
    titulo: String,
    turma_nome: String,
    fase: String,
}

#[derive(Template)]
#[template(path = "projecao.html")]
struct ProjecaoTemplate {
    sessao_id: String,
    titulo: String,
}

fn render_template<T: Template>(tpl: T) -> Response {
    match tpl.render() {
        Ok(html) => Html(html).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "erro": e.to_string() })),
        )
            .into_response(),
    }
}

/// `GET /` and `GET /login`
pub async fn login_page_handler() -> Response {
    render_template(LoginTemplate)
}

/// `GET /sala/{id}` (Estudante ou Docente autenticado)
pub async fn sala_estudante_page_handler(
    auth: AuthUser,
    Path(sessao_id): Path<String>,
    State(state): State<AppState>,
) -> Result<Response, (StatusCode, Json<Value>)> {
    let row = sqlx::query("SELECT titulo FROM sessoes WHERE id = ?")
        .bind(&sessao_id)
        .fetch_optional(&state.pool)
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "erro": e.to_string() })),
            )
        })?
        .ok_or_else(|| {
            (
                StatusCode::NOT_FOUND,
                Json(json!({ "erro": "Sessão não encontrada" })),
            )
        })?;

    Ok(render_template(SalaEstudanteTemplate {
        sessao_id,
        titulo: row.get("titulo"),
        estudante_nome: auth.nome_exibicao,
    }))
}

/// `GET /docente/{id}` (Exclusivo docente)
pub async fn painel_docente_page_handler(
    DocenteUser(_doc): DocenteUser,
    Path(sessao_id): Path<String>,
    State(state): State<AppState>,
) -> Result<Response, (StatusCode, Json<Value>)> {
    let row = sqlx::query(
        r#"
        SELECT s.titulo, s.fase, t.nome AS turma_nome
        FROM sessoes s
        JOIN turmas t ON t.id = s.turma_id
        WHERE s.id = ?
        "#,
    )
    .bind(&sessao_id)
    .fetch_optional(&state.pool)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "erro": e.to_string() })),
        )
    })?
    .ok_or_else(|| {
        (
            StatusCode::NOT_FOUND,
            Json(json!({ "erro": "Sessão não encontrada" })),
        )
    })?;

    Ok(render_template(PainelDocenteTemplate {
        sessao_id,
        titulo: row.get("titulo"),
        turma_nome: row.get("turma_nome"),
        fase: row.get("fase"),
    }))
}

/// `GET /projecao/{id}` (Exclusivo docente)
pub async fn projecao_page_handler(
    DocenteUser(_doc): DocenteUser,
    Path(sessao_id): Path<String>,
    State(state): State<AppState>,
) -> Result<Response, (StatusCode, Json<Value>)> {
    let titulo: String = sqlx::query_scalar("SELECT titulo FROM sessoes WHERE id = ?")
        .bind(&sessao_id)
        .fetch_optional(&state.pool)
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "erro": e.to_string() })),
            )
        })?
        .ok_or_else(|| {
            (
                StatusCode::NOT_FOUND,
                Json(json!({ "erro": "Sessão não encontrada" })),
            )
        })?;

    Ok(render_template(ProjecaoTemplate { sessao_id, titulo }))
}
