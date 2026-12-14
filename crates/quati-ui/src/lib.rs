//! Cliente opcional Dioxus (`quati-ui`) consumindo os contratos de `quati-core`.

use dioxus::prelude::*;
use quati_core::{FaseSala, ScoringConfig};
use serde::{Deserialize, Serialize};

/// Shared client UI state driven by `quati-core` domain types.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuatiClientState {
    pub sessao_id: String,
    pub titulo: String,
    pub fase: FaseSala,
    pub etapa_idx: usize,
    pub tempo_restante_ms: u64,
    pub scoring: ScoringConfig,
}

impl Default for QuatiClientState {
    fn default() -> Self {
        Self {
            sessao_id: String::new(),
            titulo: "Quati".to_string(),
            fase: FaseSala::Aguardando,
            etapa_idx: 0,
            tempo_restante_ms: 0,
            scoring: ScoringConfig::default(),
        }
    }
}

#[component]
pub fn QuatiApp(initial: QuatiClientState) -> Element {
    let state = use_signal(|| initial);
    let current = state.read();
    let fase_label = current.fase.as_str();

    rsx! {
        main { class: "quati-shell",
            header {
                h1 { "{current.titulo}" }
                span { "Fase: {fase_label} | Etapa {current.etapa_idx + 1}" }
            }
            SalaStatusBadge { fase: current.fase }
        }
    }
}

#[component]
pub fn SalaStatusBadge(fase: FaseSala) -> Element {
    let text = match fase {
        FaseSala::Aguardando => "Aguardando início",
        FaseSala::SlideAtivo => "Slide em exibição",
        FaseSala::QuestaoAberta => "Questão aberta",
        FaseSala::QuestaoEncerrada => "Questão encerrada",
        FaseSala::Encerrada => "Aula encerrada",
    };

    rsx! {
        div { class: "status-badge", "{text}" }
    }
}
