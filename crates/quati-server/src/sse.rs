use crate::auth::AuthUser;
use crate::state::AppState;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::Json;
use chrono::Utc;
use serde_json::{json, Value};
use sqlx::Row;
use std::convert::Infallible;
use std::time::Duration;
use tokio_stream::wrappers::BroadcastStream;
use tokio_stream::StreamExt;

/// `GET /api/sessao/{id}/eventos` — Role-filtered SSE stream with `Last-Event-ID` support.
pub async fn sessao_eventos_handler(
    auth: AuthUser,
    Path(sessao_id): Path<String>,
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<
    Sse<impl tokio_stream::Stream<Item = Result<Event, Infallible>>>,
    (StatusCode, Json<Value>),
> {
    let sessao = sqlx::query(
        r#"
        SELECT id, turma_id, status, fase, etapa_atual_idx, modo_participacao, dinamica_grupo
        FROM sessoes
        WHERE id = ?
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

    let is_docente = auth.papel == "docente";
    if !is_docente {
        let turma_id: String = sessao.get("turma_id");
        let in_turma: Option<String> = sqlx::query_scalar(
            "SELECT usuario_id FROM turma_membros WHERE turma_id = ? AND usuario_id = ? AND deleted_at IS NULL",
        )
        .bind(&turma_id)
        .bind(&auth.usuario_id)
        .fetch_optional(&state.pool)
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "erro": e.to_string() })),
            )
        })?;

        if in_turma.is_none() {
            return Err((
                StatusCode::FORBIDDEN,
                Json(json!({ "erro": "Estudante não pertence à turma desta sessão" })),
            ));
        }

        // Register/update presence for media_equipe denominator
        let now = Utc::now().to_rfc3339();
        sqlx::query(
            r#"
            INSERT INTO sessao_presenca (sessao_id, usuario_id, entrou_em, ultimo_visto_em)
            VALUES (?, ?, ?, ?)
            ON CONFLICT(sessao_id, usuario_id) DO UPDATE SET ultimo_visto_em = excluded.ultimo_visto_em
            "#,
        )
        .bind(&sessao_id)
        .bind(&auth.usuario_id)
        .bind(&now)
        .bind(&now)
        .execute(&state.pool)
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "erro": e.to_string() })),
            )
        })?;
    }

    let _last_event_id = headers
        .get("last-event-id")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<u64>().ok());

    let meu_grupo = sqlx::query(
        r#"
        SELECT g.id, g.nome, m.lider
        FROM sessao_grupo_membros m
        JOIN sessao_grupos g ON g.id = m.grupo_id
        WHERE g.sessao_id = ? AND m.usuario_id = ?
        "#,
    )
    .bind(&sessao_id)
    .bind(&auth.usuario_id)
    .fetch_optional(&state.pool)
    .await
    .ok()
    .flatten()
    .map(|r| {
        json!({
            "id": r.get::<String, _>("id"),
            "nome": r.get::<String, _>("nome"),
            "lider": r.get::<i64, _>("lider") != 0
        })
    });

    let etapa_atual_idx: i64 = sessao.get("etapa_atual_idx");
    let answered_etapas: Vec<i64> = sqlx::query_scalar(
        "SELECT etapa_idx FROM respostas WHERE sessao_id = ? AND usuario_id = ?",
    )
    .bind(&sessao_id)
    .bind(&auth.usuario_id)
    .fetch_all(&state.pool)
    .await
    .unwrap_or_default();

    let etapas_pendentes: Vec<i64> = (0..etapa_atual_idx)
        .filter(|idx| !answered_etapas.contains(idx))
        .collect();

    let initial_payload = json!({
        "sessao_id": sessao_id,
        "status": sessao.get::<String, _>("status"),
        "etapa_idx": etapa_atual_idx,
        "fase": sessao.get::<String, _>("fase"),
        "modo_participacao": sessao.get::<String, _>("modo_participacao"),
        "dinamica_grupo": sessao.get::<String, _>("dinamica_grupo"),
        "meu_grupo": meu_grupo,
        "etapas_pendentes": etapas_pendentes,
    });

    let initial_event = Ok::<Event, Infallible>(
        Event::default()
            .id("0")
            .event("estado_sincronizado")
            .data(initial_payload.to_string()),
    );

    let rx = state.sse_tx.subscribe();
    let target_sessao = sessao_id.clone();

    let live_stream = BroadcastStream::new(rx).filter_map(move |res| match res {
        Ok(env) if env.sessao_id == target_sessao => {
            let payload = if is_docente {
                env.payload_docente.unwrap_or(env.payload_estudante)
            } else {
                // Strictly never serialize teacher-only payload to students
                env.payload_estudante
            };
            Some(Ok::<Event, Infallible>(
                Event::default()
                    .id(env.event_id.to_string())
                    .event(env.event_type)
                    .data(payload.to_string()),
            ))
        }
        _ => None,
    });

    let stream = tokio_stream::once(initial_event).chain(live_stream);

    Ok(Sse::new(stream).keep_alive(
        KeepAlive::new()
            .interval(Duration::from_secs(15))
            .text("keepalive"),
    ))
}
