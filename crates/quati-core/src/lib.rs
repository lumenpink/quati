//! Modelos de domínio, máquina de estados e cálculo determinístico de pontuação do Quati.

pub mod scoring;
pub mod state;

pub use scoring::{
    calcular_media_equipe, calcular_pontos, resolve_scoring_config, ScoringConfig, ScoringOverrides,
};
pub use state::{transicionar_fase, CoreError, FaseSala, TransicaoSala};

/// Generates a global UUIDv7 string for distributed offline entities.
pub fn new_uuid_v7() -> String {
    uuid::Uuid::now_v7().to_string()
}
