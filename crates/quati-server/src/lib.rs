//! Núcleo do servidor HTTP/SSE do Quati.

pub mod acervo;
pub mod auth;
pub mod csv_import;
pub mod editor;
pub mod pbkdf2_auth;
pub mod precache;
pub mod rede;
pub mod reports;
pub mod sala;
pub mod sse;
pub mod state;
pub mod sync;
pub mod ui;

use crate::acervo::criar_sessao_handler;
use crate::auth::{
    alterar_senha_handler, login_handler, pin_reset_handler, DEFAULT_PBKDF2_ITERATIONS,
};
use crate::csv_import::importar_csv_handler;
use crate::editor::{
    editor_page_handler, ler_arquivo_handler, listar_roteiros_handler, salvar_arquivo_handler,
    upload_midia_handler,
};
use crate::precache::{
    acervo_file_handler, manifesto_handler, progresso_handler, prontidao_handler,
};
use crate::reports::{diagnostico_questoes_md_handler, relatorio_notas_csv_handler};
use crate::sala::{controle_handler, entrar_grupo_handler, responder_handler};
use crate::sse::sessao_eventos_handler;
use crate::state::AppState;
use crate::sync::{
    sync_acervo_file_handler, sync_assets_diff_handler, sync_catalogo_handler, sync_lww_handler,
    sync_sessoes_handler,
};
use crate::ui::{
    inicio_page_handler, login_page_handler, painel_docente_page_handler, projecao_page_handler,
    sala_estudante_page_handler,
};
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
        .route("/", get(login_page_handler))
        .route("/login", get(login_page_handler))
        .route("/inicio", get(inicio_page_handler))
        .route("/sala/{id}", get(sala_estudante_page_handler))
        .route("/docente/{id}", get(painel_docente_page_handler))
        .route("/projecao/{id}", get(projecao_page_handler))
        .route("/editor", get(editor_page_handler))
        .route("/api/editor/roteiros", get(listar_roteiros_handler))
        .route(
            "/api/editor/acervo/{slug}/arquivo",
            get(ler_arquivo_handler).put(salvar_arquivo_handler),
        )
        .route(
            "/api/editor/acervo/{slug}/upload",
            post(upload_midia_handler),
        )
        .route("/api/auth/login", post(login_handler))
        .route("/api/auth/senha", post(alterar_senha_handler))
        .route("/api/auth/pin-reset", post(pin_reset_handler))
        .route("/api/admin/turmas/importar-csv", post(importar_csv_handler))
        .route("/api/sessoes", post(criar_sessao_handler))
        .route("/api/sessao/{id}/eventos", get(sessao_eventos_handler))
        .route("/api/sessao/{id}/grupo/entrar", post(entrar_grupo_handler))
        .route("/api/sessao/{id}/responder", post(responder_handler))
        .route("/api/sessao/{id}/controle", post(controle_handler))
        .route(
            "/api/sessao/{id}/precache/manifesto",
            get(manifesto_handler),
        )
        .route(
            "/api/sessao/{id}/precache/progresso",
            post(progresso_handler),
        )
        .route(
            "/api/sessao/{id}/precache/prontidao",
            get(prontidao_handler),
        )
        .route(
            "/api/sessao/{id}/relatorios/notas.csv",
            get(relatorio_notas_csv_handler),
        )
        .route(
            "/api/sessao/{id}/relatorios/diagnostico.md",
            get(diagnostico_questoes_md_handler),
        )
        .route("/api/sync/catalogo", get(sync_catalogo_handler))
        .route("/api/sync/assets/diff", post(sync_assets_diff_handler))
        .route("/api/sync/acervo/{*path}", get(sync_acervo_file_handler))
        .route("/api/sync/sessoes", post(sync_sessoes_handler))
        .route("/api/sync/lww", post(sync_lww_handler))
        .route("/acervo/{*path}", get(acervo_file_handler))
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
