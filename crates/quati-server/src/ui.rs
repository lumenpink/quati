use crate::auth::{usuario_opcional, AuthUser, DocenteUser};
use crate::state::AppState;
use askama::Template;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{Html, IntoResponse, Json, Redirect, Response};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::Row;

#[derive(Template)]
#[template(path = "login.html")]
struct LoginTemplate;

#[derive(Template)]
#[template(path = "inicio.html")]
struct InicioTemplate {
    nome_exibicao: String,
    eh_docente: bool,
    sessoes: Vec<SessaoResumo>,
}

struct SessaoResumo {
    id: String,
    titulo: String,
    turma_nome: String,
    fase: String,
}

#[derive(Debug, Deserialize)]
pub struct PaginaQuery {
    next: Option<String>,
}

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

/// `GET /` e `GET /login` (#29): sensíveis à sessão.
///
/// Sem sessão válida, servem a tela de login. Com sessão válida e
/// troca de senha pendente, continuam na tela de login (é lá que o
/// fluxo de troca forçada acontece). Com sessão válida e senha em
/// dia, respondem 303 para a página inicial (`/inicio`) — ou para o
/// `?next=` local, quando presente.
pub async fn login_page_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<PaginaQuery>,
) -> Response {
    if let Some(user) = usuario_opcional(&headers, &state).await {
        if !user.deve_trocar_senha {
            let destino = q
                .next
                .filter(|n| n.starts_with('/') && !n.starts_with("//"))
                .unwrap_or_else(|| "/inicio".to_string());
            return Redirect::to(&destino).into_response();
        }
    }
    render_template(LoginTemplate)
}

/// `GET /inicio` (autenticado): página inicial pós-login (#29).
///
/// Lista as sessões existentes (título, turma, fase); para docente,
/// cada sessão ganha links para o painel e a projeção, e a página
/// linka o editor. Sem sessão válida, o extrator `AuthUser` recusa
/// com 401, como nas demais páginas protegidas.
pub async fn inicio_page_handler(
    auth: AuthUser,
    State(state): State<AppState>,
) -> Result<Response, (StatusCode, Json<Value>)> {
    let rows = sqlx::query(
        r#"
        SELECT s.id, s.titulo, s.fase, t.nome AS turma_nome
        FROM sessoes s
        JOIN turmas t ON t.id = s.turma_id
        ORDER BY s.updated_at DESC
        "#,
    )
    .fetch_all(&state.pool)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "erro": e.to_string() })),
        )
    })?;

    let sessoes = rows
        .iter()
        .map(|r| SessaoResumo {
            id: r.get("id"),
            titulo: r.get("titulo"),
            turma_nome: r.get("turma_nome"),
            fase: r.get("fase"),
        })
        .collect();

    Ok(render_template(InicioTemplate {
        nome_exibicao: auth.nome_exibicao,
        eh_docente: auth.papel == "docente",
        sessoes,
    }))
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
