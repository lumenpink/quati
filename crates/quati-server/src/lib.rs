//! Núcleo do servidor HTTP/SSE do Quati.

pub mod auth;
pub mod pbkdf2_auth;
pub mod sala;
pub mod sse;
pub mod state;

use crate::auth::{
    alterar_senha_handler, login_handler, pin_reset_handler, DEFAULT_PBKDF2_ITERATIONS,
};
use crate::sala::{controle_handler, entrar_grupo_handler, responder_handler};
use crate::sse::sessao_eventos_handler;
use crate::state::AppState;
use axum::extract::State;
use axum::response::Json;
use axum::routing::{get, post};
use axum::Router;
use serde_json::{json, Value};
use sqlx::SqlitePool;

/// Builds the Axum router with default production state (`100_000` PBKDF2 iterations).
pub fn app_router(pool: SqlitePool) -> Router {
    app_router_with_state(AppState::new(pool, DEFAULT_PBKDF2_ITERATIONS))
}

/// Builds the Axum router using an explicit `AppState` (useful for tests and runtime injection).
pub fn app_router_with_state(state: AppState) -> Router {
    Router::new()
        .route("/health", get(health_handler))
        .route("/api/auth/login", post(login_handler))
        .route("/api/auth/senha", post(alterar_senha_handler))
        .route("/api/auth/pin-reset", post(pin_reset_handler))
        .route("/api/sessao/{id}/eventos", get(sessao_eventos_handler))
        .route("/api/sessao/{id}/grupo/entrar", post(entrar_grupo_handler))
        .route("/api/sessao/{id}/responder", post(responder_handler))
        .route("/api/sessao/{id}/controle", post(controle_handler))
        .with_state(state)
}

async fn health_handler(State(state): State<AppState>) -> Json<Value> {
    let db_ok = sqlx::query_scalar::<_, i64>("SELECT 1")
        .fetch_one(&state.pool)
        .await
        .is_ok();
    Json(json!({
        "status": if db_ok { "ok" } else { "degraded" },
        "db": if db_ok { "wal" } else { "error" }
    }))
}
