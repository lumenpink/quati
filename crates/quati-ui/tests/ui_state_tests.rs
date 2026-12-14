use quati_core::{FaseSala, ScoringConfig};
use quati_ui::QuatiClientState;

#[test]
fn test_quati_ui_state_contracts_from_quati_core() {
    let state = QuatiClientState {
        sessao_id: "0193-test".to_string(),
        titulo: "Física — Cinemática".to_string(),
        fase: FaseSala::QuestaoAberta,
        etapa_idx: 2,
        tempo_restante_ms: 30_000,
        scoring: ScoringConfig::default(),
    };
    assert_eq!(state.fase.as_str(), "questao_aberta");
    assert_eq!(state.scoring.pontos, 1000);
}
