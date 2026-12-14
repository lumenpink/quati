use crate::precache::{PrecacheConfig, SessaoPrecache};
use joaju_quiz::{Question, Roteiro};
use joaju_slides::RenderedSlideHtml;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::SqlitePool;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use tokio::sync::{broadcast, Mutex, RwLock};
use tokio::time::Instant;

/// Loaded stage in memory for an active classroom session.
#[derive(Debug, Clone)]
pub enum EtapaCarregada {
    Slides {
        slides: Vec<RenderedSlideHtml>,
    },
    Questao {
        questao: Question,
        enunciado_html: String,
        explicacao_html: Option<String>,
        opcoes_html: Vec<String>,
    },
}

/// In-memory runtime content and ordering for an active session.
#[derive(Debug, Clone)]
pub struct ActiveSessionRuntime {
    pub roteiro: Roteiro,
    pub etapas: Vec<EtapaCarregada>,
    pub seed_sessao: u64,
}

/// Role-filtered SSE broadcast envelope.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessaoSseEnvelope {
    pub sessao_id: String,
    pub event_id: u64,
    pub event_type: String,
    pub payload_estudante: Value,
    /// Present only when teacher view has extra private fields (e.g. `notas_docente`).
    pub payload_docente: Option<Value>,
}

/// Shared application state for Axum handlers.
#[derive(Clone)]
pub struct AppState {
    pub pool: SqlitePool,
    pub sse_tx: broadcast::Sender<SessaoSseEnvelope>,
    pub next_event_id: Arc<AtomicU64>,
    pub sessions: Arc<RwLock<HashMap<String, ActiveSessionRuntime>>>,
    pub pbkdf2_iterations: u32,
    pub acervo_dir: PathBuf,
    pub sync_token: String,
    /// Estado de precache por sessão (#17): manifesto cacheado + progresso por cliente.
    pub precache: Arc<RwLock<HashMap<String, SessaoPrecache>>>,
    /// Configuração global do precache (limiar padrão, taxa por cliente, jitter).
    pub precache_config: PrecacheConfig,
    /// Próximo instante de envio permitido por cliente (pacing do limite de taxa).
    pub taxa_slots: Arc<Mutex<HashMap<String, Arc<Mutex<Instant>>>>>,
}

impl AppState {
    pub fn new(pool: SqlitePool, pbkdf2_iterations: u32) -> Self {
        let default_acervo = std::env::var("QUATI_ACERVO_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from("acervo"));
        Self::with_acervo(pool, pbkdf2_iterations, default_acervo)
    }

    pub fn with_acervo(pool: SqlitePool, pbkdf2_iterations: u32, acervo_dir: PathBuf) -> Self {
        let sync_token = std::env::var("QUATI_SYNC_TOKEN")
            .unwrap_or_else(|_| "quati-dev-sync-token".to_string());
        let (sse_tx, _) = broadcast::channel(256);
        Self {
            pool,
            sse_tx,
            next_event_id: Arc::new(AtomicU64::new(1)),
            sessions: Arc::new(RwLock::new(HashMap::new())),
            pbkdf2_iterations,
            acervo_dir,
            sync_token,
            precache: Arc::new(RwLock::new(HashMap::new())),
            precache_config: PrecacheConfig::from_env(),
            taxa_slots: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn publish_sse(
        &self,
        sessao_id: &str,
        event_type: &str,
        payload_estudante: Value,
        payload_docente: Option<Value>,
    ) {
        let event_id = self.next_event_id.fetch_add(1, Ordering::Relaxed);
        let _ = self.sse_tx.send(SessaoSseEnvelope {
            sessao_id: sessao_id.to_string(),
            event_id,
            event_type: event_type.to_string(),
            payload_estudante,
            payload_docente,
        });
    }
}
